//! USB 2, direct root ports only. One outstanding interrupt IN TD per slot.
use super::{Arena, Block, Controller, Report, Result, Ring, SLOTS, Trb, alloc, hid, serial};
use core::sync::atomic::{Ordering, fence};

const IOC: u32 = 1 << 5;
const IN: u32 = 1 << 16;

struct Control {
    slot: u32,
    ring: Ring<32>,
    buffer: Block,
}

impl Control {
    /// GET_DESCRIPTOR or no-data OUT requests only. A status completion
    /// transfers ownership of the data buffer back to the CPU.
    fn request(&mut self, hc: &mut Controller, request: [u8; 8], data: &mut [u8]) -> Result<()> {
        let length = u16::from_le_bytes([request[6], request[7]]) as usize;
        if length != data.len() || length > 512 {
            return Err("control length");
        }
        let trt = if length > 0 { 3 << 16 } else { 0 };
        self.ring
            .push(Trb::new(2, u64::from_le_bytes(request), 8, 1 << 6 | trt));
        if length > 0 {
            self.buffer.clear();
            self.ring
                .push(Trb::new(3, self.buffer.address(), length as u32, IN));
        }
        let status = self
            .ring
            .push(Trb::new(4, 0, 0, IOC | if length == 0 { IN } else { 0 }));
        hc.doorbell(self.slot, 1);
        let event = hc.completion(32, status)?;
        if !transfer_endpoint(event, self.slot, 1) || event.status & 0xff_ffff != 0 {
            return Err("control completion");
        }
        for (i, b) in data.iter_mut().enumerate() {
            *b = self.buffer.read(i / 4).to_le_bytes()[i % 4];
        }
        Ok(())
    }

    fn descriptor(&mut self, hc: &mut Controller, kind: u8, out: &mut [u8]) -> Result<()> {
        let [lo, hi] = (out.len() as u16).to_le_bytes();
        self.request(hc, [0x80, 6, 0, kind, 0, 0, lo, hi], out)
    }
}

fn transfer_endpoint(event: Trb, slot: u32, dci: u32) -> bool {
    event.kind() == 32
        && event.slot() == slot
        && (event.control >> 16) & 31 == dci
        && event.control & (1 << 2) == 0 // TRB pointer, not Event Data
}

pub(super) enum InputReport {
    Mouse(Report),
    Keyboard([u8; 8]),
}

pub(super) struct Input {
    slot: u32,
    pub(super) kind: hid::Kind,
    ring: Ring<16>,
    buffer: Block,
    dci: u32,
    packet: u32,
    pending: u64,
}

impl Input {
    pub(super) fn submit(&mut self, hc: &Controller) {
        // ISP as well as IOC: a three-byte boot report may be a short packet.
        self.pending = self.ring.push(Trb::new(
            1,
            self.buffer.address(),
            self.packet,
            IOC | 1 << 2,
        ));
        hc.doorbell(self.slot, self.dci);
    }

    pub(super) fn receive(&self, event: Trb) -> Result<InputReport> {
        if !transfer_endpoint(event, self.slot, self.dci)
            || event.parameter != self.pending
            || !matches!(event.code(), 1 | 13)
            || !self
                .kind
                .valid_report(self.packet, event.status & 0xff_ffff)
        {
            return Err("HID transfer");
        }
        let first = self.buffer.read(0).to_le_bytes();
        match self.kind {
            hid::Kind::Mouse => Report::decode(&first)
                .map(InputReport::Mouse)
                .ok_or("short mouse report"),
            hid::Kind::Keyboard => {
                let mut report = [0; 8];
                report[..4].copy_from_slice(&first);
                report[4..].copy_from_slice(&self.buffer.read(1).to_le_bytes());
                Ok(InputReport::Keyboard(report))
            }
        }
    }
}

impl Controller {
    fn doorbell(&self, slot: u32, dci: u32) {
        fence(Ordering::Release);
        self.regs.write(self.db + slot as usize * 4, dci);
    }

    pub(super) fn enumerate(&mut self, arena: &mut Arena) -> Result<[Option<Input>; SLOTS]> {
        let mut inputs: [Option<Input>; SLOTS] = [const { None }; SLOTS];
        let ports = self.regs.read(4) >> 24;
        for port in 1..=ports {
            let reg = self.op + 0x400 + (port as usize - 1) * 16;
            if self.regs.read(reg) & 1 == 0 {
                continue;
            }
            let (slot, speed) = self.reset_and_enable(port, reg)?;
            let index = (slot - 1) as usize;
            if inputs[index].is_some() {
                return Err("duplicate slot");
            }
            let input = self.configure(arena, port, speed, slot)?;
            if inputs
                .iter()
                .flatten()
                .any(|other| other.kind == input.kind)
            {
                return Err("duplicate HID type");
            }
            inputs[index] = Some(input);
            if inputs.iter().all(Option::is_some) {
                break;
            }
        }
        Ok(inputs)
    }

    fn reset_and_enable(&mut self, port: u32, reg: usize) -> Result<(u32, u32)> {
        // Preserve port power; don't echo PED or the change bits when requesting reset.
        self.regs.write(reg, 1 << 9 | 1 << 4);
        self.regs.wait(reg, (1 << 4) | 3, 3, "port reset")?;
        let state = self.regs.read(reg);
        self.regs.write(reg, 1 << 9 | (state & 0xfe0000));
        let speed = (state >> 10) & 15;
        if !(1..=3).contains(&speed) {
            return Err("unsupported USB speed");
        }
        serial::print(format_args!("CITROS: port={port} speed={speed}\r\n"));
        let slot = self.command(Trb::new(9, 0, 0, 0))?.slot();
        if !(1..=SLOTS as u32).contains(&slot) {
            return Err("enable slot");
        }
        Ok((slot, speed))
    }

    fn configure(&mut self, arena: &mut Arena, port: u32, speed: u32, slot: u32) -> Result<Input> {
        let context = if self.regs.read(0x10) & 4 == 0 { 8 } else { 16 }; // words
        let output = alloc(arena, 32 * context * 4)?;
        let input = alloc(arena, 33 * context * 4)?;
        self.dcbaa.write(slot as usize * 2, output.address() as u32);
        let mut ep0 = Control {
            slot,
            ring: Ring::new(alloc(arena, 512)?),
            buffer: alloc(arena, 512)?,
        };
        input.write(1, 3); // add slot and control endpoint
        input.write(context, 1 << 27 | speed << 20);
        input.write(context + 1, port << 16);
        let control = 2 * context;
        let max_packet = if speed == 3 { 64 } else { 8 };
        input.write(control + 1, max_packet << 16 | 4 << 3 | 3 << 1);
        input.write(control + 2, ep0.ring.base() as u32 | 1);
        input.write(control + 4, 8);
        self.command(Trb::new(11, input.address(), 0, slot << 24))
            .map_err(|_| "address device")?;

        let mut device = [0; 18];
        ep0.descriptor(self, 1, &mut device)
            .map_err(|_| "device descriptor")?;
        if device[..2] != [18, 1] || device[7] as u32 != max_packet || device[17] == 0 {
            return Err("unsupported device descriptor");
        }
        let mut cfg = [0; 512];
        ep0.descriptor(self, 2, &mut cfg[..9])
            .map_err(|_| "configuration header")?;
        let length = hid::configuration_length(&cfg[..9]).ok_or("configuration size")?;
        let cfg = cfg.get_mut(..length).ok_or("configuration too large")?;
        ep0.descriptor(self, 2, cfg)
            .map_err(|_| "configuration descriptor")?;
        let hid = hid::parse(cfg).ok_or("not a boot HID")?;
        serial::print(format_args!("CITROS: HID {:?} slot={slot}\r\n", hid.kind));
        ep0.request(self, [0, 9, hid.configuration, 0, 0, 0, 0, 0], &mut [])
            .map_err(|_| "set configuration")?;
        ep0.request(self, [0x21, 11, 0, 0, hid.interface, 0, 0, 0], &mut [])
            .map_err(|_| "boot protocol")?;

        let dci = hid.endpoint as u32 * 2 + 1;
        let packet = hid.packet as u32;
        let interval = match speed {
            3 if hid.interval <= 16 => hid.interval as u32 - 1,
            1 | 2 => hid.interval.ilog2() + 3,
            _ => return Err("invalid endpoint interval"),
        };
        let input_device = Input {
            slot,
            kind: hid.kind,
            ring: Ring::new(alloc(arena, 256)?),
            buffer: alloc(arena, 64)?,
            dci,
            packet,
            pending: 0,
        };
        input.clear();
        input.write(1, 1 | 1 << dci);
        input.write(context, dci << 27 | speed << 20);
        input.write(context + 1, port << 16);
        let ep = (dci as usize + 1) * context;
        input.write(ep, interval << 16);
        input.write(ep + 1, packet << 16 | 7 << 3 | 3 << 1); // Interrupt IN
        input.write(ep + 2, input_device.ring.base() as u32 | 1);
        input.write(ep + 4, packet << 16 | packet);
        self.command(Trb::new(12, input.address(), 0, slot << 24))
            .map_err(|_| "configure endpoint")?;
        Ok(input_device)
    }
}
