//! USB 2, direct root port only. One active slot and one outstanding IN TD.
use super::{Arena, Block, Controller, Report, Result, Ring, Trb, alloc, hid, serial};
use core::sync::atomic::{Ordering, fence};

const IOC: u32 = 1 << 5;
const IN: u32 = 1 << 16;

struct Control {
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
        hc.doorbell(1);
        hc.completion(32, status)?;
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

pub(super) struct Input {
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
        hc.doorbell(self.dci);
    }

    pub(super) fn receive(&self, event: Trb) -> Result<Report> {
        if event.kind() != 32
            || event.slot() != 1
            || (event.control >> 16) & 31 != self.dci
            || event.parameter != self.pending
            || !matches!(event.code(), 1 | 13)
        {
            return Err("mouse transfer");
        }
        let used = self
            .packet
            .checked_sub(event.status & 0xff_ffff)
            .ok_or("residual")?;
        let data = self.buffer.read(0).to_le_bytes();
        Report::decode(&data[..used.min(4) as usize]).ok_or("short mouse report")
    }
}

impl Controller {
    fn doorbell(&self, dci: u32) {
        fence(Ordering::Release);
        self.regs.write(self.db + 4, dci);
    }

    pub(super) fn enumerate(&mut self, arena: &mut Arena) -> Result<Option<Input>> {
        let ports = self.regs.read(4) >> 24;
        let port_reg = |p: u32| self.op + 0x400 + (p as usize - 1) * 16;
        let Some(port) = (1..=ports).find(|&p| self.regs.read(port_reg(p)) & 1 != 0) else {
            return Ok(None);
        };
        let reg = port_reg(port);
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
        if self.command(Trb::new(9, 0, 0, 0))?.slot() != 1 {
            return Err("enable slot");
        }
        let context = if self.regs.read(0x10) & 4 == 0 { 8 } else { 16 }; // words
        let output = alloc(arena, 32 * context * 4)?;
        let input = alloc(arena, 33 * context * 4)?;
        self.dcbaa.write(2, output.address() as u32);
        let mut ep0 = Control {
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
        self.command(Trb::new(11, input.address(), 0, 1 << 24))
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
        let m = hid::parse(cfg).ok_or("not a boot mouse")?;
        serial::print(format_args!("CITROS: HID {m:?}\r\n"));
        ep0.request(self, [0, 9, m.configuration, 0, 0, 0, 0, 0], &mut [])
            .map_err(|_| "set configuration")?;
        ep0.request(self, [0x21, 11, 0, 0, m.interface, 0, 0, 0], &mut [])
            .map_err(|_| "boot protocol")?;

        let dci = m.endpoint as u32 * 2 + 1;
        let packet = m.packet as u32;
        let interval = match speed {
            3 if m.interval <= 16 => m.interval as u32 - 1,
            1 | 2 => m.interval.ilog2() + 3,
            _ => return Err("invalid endpoint interval"),
        };
        let mouse = Input {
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
        input.write(ep + 2, mouse.ring.base() as u32 | 1);
        input.write(ep + 4, packet << 16 | packet);
        self.command(Trb::new(12, input.address(), 0, 1 << 24))
            .map_err(|_| "configure endpoint")?;
        Ok(Some(mouse))
    }
}
