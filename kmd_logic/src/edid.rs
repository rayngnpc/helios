//! Virtual-monitor EDID 1.4. No allocation, runtime globals, or WDK dependency.
//! The 128-byte base block can represent only 12-bit extents and 16-bit clocks.
//! `build_edid` returns None rather than wrapping/truncating a mode; `describe` then falls back.
//! Wire contract: VESA E-EDID A2, sections 3.4, 3.6, 3.10.

use crate::vsync_deadline::DEFAULT_HZ;

/// The description of a monitor that shows `w` x `h` at `hz`.
///
/// The base block ends at 4095 pixels and 655.35 MHz: 1080p at 242 Hz, 1440p at
/// 137, 4K at 61. Beyond that it is a plain fallback, the same picture at 60 Hz
/// or, if even that is too large, half of it, and half again. The real mode is
/// the one the driver names itself (`DxgkDdiRecommendMonitorModes` and the VidPn
/// target mode), which has no such limits. An extension block would not help:
/// Windows ignores DisplayID 1.x, and reads 2.0 only since Windows 11.
/// None only for an empty extent, or an identity that EDID cannot hold.
pub fn describe(
    mut w: u32,
    mut h: u32,
    hz: u32,
    name: &str,
    publisher: &str,
    model_year: u16,
) -> Option<[u8; 128]> {
    let block = |w, h, hz| build_edid(w, h, hz, name, publisher, model_year);
    let exact = block(w, h, hz);
    if exact.is_some() {
        return exact;
    }
    while w != 0 && h != 0 {
        let plain = block(w, h, DEFAULT_HZ);
        if plain.is_some() {
            return plain;
        }
        (w, h) = (w / 2, h / 2);
    }
    None
}

pub fn build_edid(
    w: u32,
    h: u32,
    hz: u32,
    name: &str,
    publisher: &str,
    model_year: u16,
) -> Option<[u8; 128]> {
    if !(1..=4095).contains(&w)
        || !(1..=4095).contains(&h)
        || hz == 0
        || !(1990..=2245).contains(&model_year)
        || [name, publisher].iter().any(|text| {
            text.is_empty() || text.len() > 12 || !text.bytes().all(|b| (32..=126).contains(&b))
        })
    {
        return None;
    }
    let hb: u32 = ((w / 4) & !7).max(160);
    let vb: u32 = 45;
    let ht = w + hb;
    let vt = h + vb;
    let pc = (ht as u64 * vt as u64 * hz as u64) / 10_000;
    if !(1..=65535).contains(&pc) {
        return None;
    }
    let pc = pc as u32;
    let mut e = [0u8; 128];
    // Header + manufacturer "HLS" (5-bit letters, A=1) + product 0x0001.
    e[0..8].copy_from_slice(&[0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00]);
    let mfg: u16 = (8 << 10) | (12 << 5) | 19;
    e[8] = (mfg >> 8) as u8;
    e[9] = (mfg & 0xFF) as u8;
    e[10] = 0x01;
    e[16] = 0xFF; // Model year, not a fabricated manufacture week.
    e[17] = (model_year - 1990) as u8;
    e[18] = 1; // EDID 1.4
    e[19] = 4;
    e[20] = 0xA0; // Digital, 8bpc; no physical connector standard is claimed.
                  // The virtual display has no physical dimensions. Encode its aspect ratio
                  // when EDID can represent it; 0/0 means unspecified for extreme ratios.
    let ratio = if w >= h {
        (w * 100 + h / 2) / h
    } else {
        (h * 100 + w / 2) / w
    };
    if (100..=354).contains(&ratio) {
        e[if w >= h { 21 } else { 22 }] = (ratio - 99) as u8;
    }
    e[23] = 120; // gamma 2.2
    e[24] = 0x06; // sRGB, preferred native timing, no continuous-frequency claim
    e[25..35].copy_from_slice(&[0xEE, 0x91, 0xA3, 0x54, 0x4C, 0x99, 0x26, 0x0F, 0x50, 0x54]);
    // Standard timings unused (0x0101 × 8).
    for b in e.iter_mut().take(54).skip(38) {
        *b = 0x01;
    }
    // Detailed Timing Descriptor 1 (bytes 54..72): w × h, ~hz.
    let hfp = (hb / 3).min(88);
    let hsw = (hb / 5).min(44);
    let (vfp, vsw) = (3u32, 5u32);
    let d = &mut e[54..72];
    d[0] = (pc & 0xFF) as u8;
    d[1] = (pc >> 8) as u8;
    d[2] = (w & 0xFF) as u8;
    d[3] = (hb & 0xFF) as u8;
    d[4] = ((((w >> 8) & 0xF) << 4) | ((hb >> 8) & 0xF)) as u8;
    d[5] = (h & 0xFF) as u8;
    d[6] = (vb & 0xFF) as u8;
    d[7] = ((((h >> 8) & 0xF) << 4) | ((vb >> 8) & 0xF)) as u8;
    d[8] = (hfp & 0xFF) as u8;
    d[9] = (hsw & 0xFF) as u8;
    d[10] = (((vfp & 0xF) << 4) | (vsw & 0xF)) as u8;
    d[17] = 0x1E; // digital separate sync, +H +V
                  // No synthetic range-limit descriptor: this virtual display advertises its
                  // explicit timing only (E-EDID 1.4 section 3.10.3.3 makes ranges optional).
                  // ASCII text identifies the software publisher; HLS remains a stable PnP ID.
    text_descriptor(&mut e[72..90], 0xFE, publisher);
    // Descriptor 3: shared product name (0xFC). The build validates the EDID limit.
    text_descriptor(&mut e[90..108], 0xFC, name);
    // Descriptor 4: unused (0x10).
    e[108..113].copy_from_slice(&[0x00, 0x00, 0x00, 0x10, 0x00]);
    // Byte 126 = extension count (0). Byte 127 = checksum: sum of all 128 == 0 mod 256.
    let sum: u32 = e[..127].iter().map(|&b| b as u32).sum();
    e[127] = ((256 - (sum % 256)) % 256) as u8;
    Some(e)
}

fn text_descriptor(bytes: &mut [u8], tag: u8, text: &str) {
    bytes[3] = tag;
    bytes[5..].fill(b' ');
    bytes[5..5 + text.len()].copy_from_slice(text.as_bytes());
    bytes[5 + text.len()] = b'\n';
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_roundtrips_without_inventing_a_panel_or_frequency_range() {
        for (w, h) in [
            (320, 240),
            (1896, 1066),
            (1920, 1080),
            (3840, 2160),
            (1080, 1920),
        ] {
            let e = build_edid(w, h, 60, "Helios vGPU", "WinBoat", 2026).unwrap();
            assert_eq!(e.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)), 0);
            assert_eq!(u32::from(e[56]) | (u32::from(e[58] >> 4) << 8), w);
            assert_eq!(u32::from(e[59]) | (u32::from(e[61] >> 4) << 8), h);
            assert_eq!(&e[12..16], &[0; 4]); // No fabricated serial number.
            assert_eq!(&e[16..20], &[255, 36, 1, 4]); // Model year 2026, EDID 1.4.
            assert!(e[21] == 0 || e[22] == 0); // Aspect ratio, never centimeters.
            assert_eq!(&e[77..85], b"WinBoat\n");
            assert_eq!(&e[95..107], b"Helios vGPU\n");
            assert_eq!(e[75], 0xFE); // Publisher text replaces the false ranges.
            let ht = w + (((w / 4) & !7).max(160));
            let vt = h + 45;
            let clock = u32::from(u16::from_le_bytes([e[54], e[55]])) * 10_000;
            assert!(clock <= ht * vt * 60 && ht * vt * 60 - clock < 10_000);
        }
    }

    /// What Windows reads from the block: the extent, and the rate in tenths of a hertz.
    fn read(e: &[u8; 128]) -> (u32, u32, u64) {
        let (high_w, high_h) = (u32::from(e[58]), u32::from(e[61]));
        let w = u32::from(e[56]) | ((high_w >> 4) << 8);
        let h = u32::from(e[59]) | ((high_h >> 4) << 8);
        let total_w = w + (u32::from(e[57]) | ((high_w & 0xF) << 8));
        let total_h = h + (u32::from(e[60]) | ((high_h & 0xF) << 8));
        let clock = u64::from(u16::from_le_bytes([e[54], e[55]])) * 10_000;
        let frame = u64::from(total_w) * u64::from(total_h);
        (w, h, (clock * 10 + frame / 2) / frame)
    }

    #[test]
    fn every_screen_has_a_description() {
        for (w, h, highest_exact) in [
            (1280, 720, 360),
            (1908, 1004, 240),
            (1920, 1080, 240),
            (1920, 1200, 165),
            (2560, 1440, 120),
            (3440, 1440, 75),
            (3840, 2160, 60),
            (5120, 1440, 0),
            (5120, 2880, 0),
            (7680, 4320, 0),
        ] {
            for hz in [60, 75, 120, 144, 165, 240, 360, 540] {
                let e = describe(w, h, hz, "Helios vGPU", "WinBoat", 2026).unwrap();
                assert_eq!(e.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)), 0);
                let (shown_w, shown_h, tenths) = read(&e);
                let (want_w, want_h, want_hz) = match highest_exact {
                    0 => (w / 2, h / 2, 60),
                    top if hz <= top => (w, h, hz),
                    _ => (w, h, 60),
                };
                assert_eq!((shown_w, shown_h), (want_w, want_h), "{w}x{h}@{hz}");
                assert!(
                    tenths.abs_diff(u64::from(want_hz) * 10) <= 1,
                    "{w}x{h}@{hz}: {tenths}"
                );
            }
        }
    }

    #[test]
    fn the_description_of_an_odd_extent_still_fits() {
        for (w, h) in [
            (320, 240),
            (1080, 1920),
            (16384, 240),
            (4095, 4095),
            (16384, 16384),
        ] {
            for hz in [24, 60, 1000, u32::MAX] {
                assert!(describe(w, h, hz, "Helios vGPU", "WinBoat", 2026).is_some());
            }
        }
        assert!(describe(0, 1080, 60, "Helios vGPU", "WinBoat", 2026).is_none());
        assert!(describe(1920, 1080, 60, "Too long a product", "WinBoat", 2026).is_none());
        assert!(build_edid(1920, 1080, 0, "Helios vGPU", "WinBoat", 2026).is_none());
    }

    #[test]
    fn invalid_extents_and_identity_are_refused() {
        for (w, h) in [
            (0, 1080),
            (1920, 0),
            (4096, 2160),
            (4095, 4095),
            (u32::MAX, u32::MAX),
        ] {
            assert!(build_edid(w, h, 60, "Helios vGPU", "WinBoat", 2026).is_none());
        }
        for name in ["", "Too long a product", "Bad\nName", "Non-ASCII é"] {
            assert!(build_edid(1920, 1080, 60, name, "WinBoat", 2026).is_none());
        }
        assert!(build_edid(1920, 1080, 60, "Helios vGPU", "Publisher too long", 2026).is_none());
        assert!(build_edid(1920, 1080, 60, "Helios vGPU", "WinBoat", 1989).is_none());
        assert!(build_edid(1920, 1080, 60, "Helios vGPU", "WinBoat", 2246).is_none());
    }
}
