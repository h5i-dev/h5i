//! The keyboard logic of embassy's `stm32f4/src/bin/usb_hid_keyboard.rs`,
//! as an h5i-app kernel.
//!
//! The original sends a report with the key `a` down when the button goes
//! down and an empty one when it comes up, and on a failed write only logs
//! a warning. A lost release leaves `a` held on the host, repeating.
//!
//! Here the kernel keeps what the button wants and what the host last
//! acknowledged. `pending` is the report to send while they differ;
//! `on_sent` records a write that went through. `proofs/` proves that the
//! reports are the boot-keyboard layout with exactly `a` down or no key
//! down, that a report is pending exactly while the host is out of date,
//! that a failed write keeps it pending (a release is never lost), that a
//! successful one brings the host up to date, that no report is sent twice
//! in a row, and how the LED byte of an output report is read.

#![no_std]

/// The HID usage of the `a` key.
pub const KEY_A: u8 = 0x04;
pub const REPORT_LEN: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keyboard {
    /// The button is down.
    pub down: bool,
    /// Whether the last report the host acknowledged had `a` down; `None`
    /// before any (after a bus reset the host assumes no key is down).
    pub acked: Option<bool>,
}

pub const INITIAL: Keyboard = Keyboard {
    down: false,
    acked: None,
};

/// The 8-byte boot-protocol keyboard report: modifiers, reserved, 6 keys.
pub fn report(down: bool) -> [u8; REPORT_LEN] {
    [0, 0, if down { KEY_A } else { 0 }, 0, 0, 0, 0, 0]
}

/// The host's view of the key: no key until told otherwise.
pub fn host_down(k: &Keyboard) -> bool {
    match k.acked {
        Some(d) => d,
        None => false,
    }
}

pub fn on_button(k: &Keyboard, down: bool) -> Keyboard {
    Keyboard {
        down,
        acked: k.acked,
    }
}

/// A bus reset: the host forgets the keys.
pub fn on_reset(k: &Keyboard) -> Keyboard {
    Keyboard {
        down: k.down,
        acked: None,
    }
}

/// The report to send, while the host's view differs from the button.
pub fn pending(k: &Keyboard) -> Option<[u8; REPORT_LEN]> {
    if host_down(k) != k.down {
        Some(report(k.down))
    } else {
        None
    }
}

/// After trying to send `pending(k)`: the host has it if the write went
/// through.
pub fn on_sent(k: &Keyboard, ok: bool) -> Keyboard {
    if ok {
        Keyboard {
            down: k.down,
            acked: Some(k.down),
        }
    } else {
        *k
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Leds {
    pub num_lock: bool,
    pub caps_lock: bool,
    pub scroll_lock: bool,
}

/// The LED byte of an output report (HID usage page 8, bits 0-2).
pub fn leds(b: u8) -> Leds {
    Leds {
        num_lock: b & 0x01 != 0,
        caps_lock: b & 0x02 != 0,
        scroll_lock: b & 0x04 != 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lost_release_is_resent() {
        let k = on_button(&INITIAL, true);
        assert_eq!(pending(&k), Some([0, 0, 4, 0, 0, 0, 0, 0]));
        let k = on_sent(&k, true);
        assert_eq!(pending(&k), None);
        let k = on_button(&k, false);
        let k = on_sent(&k, false); // lost
        assert_eq!(pending(&k), Some([0; 8]));
        let k = on_sent(&k, true);
        assert_eq!(pending(&k), None);
    }
}
