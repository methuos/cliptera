//! Reading and moving the timestamps inside pieces of a stream: MPEG-TS,
//! as Twitch, Kick and YouTube's HLS send, and fragmented MP4, as YouTube's
//! "from the start" pieces are.

/// MPEG timestamps have 33 bits.
pub const WRAP: u64 = 1 << 33;
/// Ticks of an MPEG timestamp in a second.
pub const TICKS: f64 = 90_000.0;
const PACKET: usize = 188;

/// Where a packet's contents start, or `None` if it has none.
fn contents(packet: &[u8]) -> Option<usize> {
    if packet[0] != 0x47 || packet[3] & 0x10 == 0 {
        return None;
    }
    Some(if packet[3] & 0x20 != 0 {
        5 + usize::from(packet[4])
    } else {
        4
    })
}

fn stamp(t: &[u8]) -> u64 {
    (u64::from(t[0] >> 1 & 0x07) << 30)
        | (u64::from(t[1]) << 22)
        | (u64::from(t[2] >> 1) << 15)
        | (u64::from(t[3]) << 7)
        | u64::from(t[4] >> 1)
}

fn set_stamp(t: &mut [u8], time: u64) {
    t[0] = t[0] & 0xF1 | ((time >> 29) & 0x0E) as u8;
    t[1] = (time >> 22) as u8;
    t[2] = t[2] & 0x01 | ((time >> 14) & 0xFE) as u8;
    t[3] = (time >> 7) as u8;
    t[4] = t[4] & 0x01 | ((time << 1) & 0xFE) as u8;
}

/// Where in `packet` the timestamps of the frame starting there are: when
/// it is shown and, if that is another time, when it is decoded.
fn frame_stamps(packet: &[u8]) -> Option<(u8, usize, Option<usize>)> {
    if packet[1] & 0x40 == 0 {
        return None;
    }
    let start = contents(packet)?;
    let head = packet.get(start..start + 14)?;
    if head[..3] != [0, 0, 1] || head[7] & 0x80 == 0 {
        return None;
    }
    // These streams have no such header.
    if matches!(head[3], 0xBC | 0xBE | 0xBF | 0xF0..=0xF2 | 0xF8 | 0xFF) {
        return None;
    }
    let decoded = (head[7] & 0x40 != 0 && packet.len() >= start + 19).then_some(start + 14);
    Some((head[3], start + 9, decoded))
}

/// When the first picture of an MPEG-TS piece is shown, in 90 kHz ticks.
pub fn picture_time(piece: &[u8]) -> Option<u64> {
    piece
        .as_chunks::<PACKET>()
        .0
        .iter()
        .find_map(|packet| match frame_stamps(packet) {
            Some((0xE0..=0xEF, shown, _)) => Some(stamp(&packet[shown..shown + 5])),
            _ => None,
        })
}

/// Moves everything in an MPEG-TS piece `later` ticks, around the wrap.
pub fn move_ts(piece: &mut [u8], later: u64) {
    if later.is_multiple_of(WRAP) {
        return;
    }
    for packet in piece.as_chunks_mut::<PACKET>().0 {
        // The clock the timestamps are read by.
        if packet[0] == 0x47 && packet[3] & 0x20 != 0 && packet[4] >= 7 && packet[5] & 0x10 != 0 {
            let clock = &mut packet[6..11];
            let time = (u64::from(clock[0]) << 25)
                | (u64::from(clock[1]) << 17)
                | (u64::from(clock[2]) << 9)
                | (u64::from(clock[3]) << 1)
                | u64::from(clock[4] >> 7);
            let time = (time + later) % WRAP;
            clock[0] = (time >> 25) as u8;
            clock[1] = (time >> 17) as u8;
            clock[2] = (time >> 9) as u8;
            clock[3] = (time >> 1) as u8;
            clock[4] = clock[4] & 0x7F | ((time & 1) << 7) as u8;
        }
        let Some((_, shown, decoded)) = frame_stamps(packet) else {
            continue;
        };
        for at in std::iter::once(shown).chain(decoded) {
            let time = (stamp(&packet[at..at + 5]) + later) % WRAP;
            set_stamp(&mut packet[at..at + 5], time);
        }
    }
}

/// The boxes in `bytes[from..to]`: name, and where their contents are. The
/// last one may be cut short.
fn boxes(bytes: &[u8], from: usize, to: usize) -> Vec<([u8; 4], usize, usize)> {
    let mut found = Vec::new();
    let mut at = from;
    while at + 8 <= to {
        let name: [u8; 4] = bytes[at + 4..at + 8].try_into().unwrap_or_default();
        let (length, head) =
            match u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap_or([0; 4])) {
                1 if at + 16 <= to => (
                    u64::from_be_bytes(bytes[at + 8..at + 16].try_into().unwrap_or([0; 8])),
                    16,
                ),
                0 => ((to - at) as u64, 8),
                length => (u64::from(length), 8),
            };
        if length < head as u64 {
            break;
        }
        let end = usize::try_from(length).map_or(to, |length| at.saturating_add(length).min(to));
        found.push((name, at + head, end));
        at = end;
    }
    found
}

/// The contents of the boxes at `path`, each inside the one before.
fn inside(bytes: &[u8], path: &[&[u8; 4]]) -> Vec<(usize, usize)> {
    let mut places = vec![(0, bytes.len())];
    for name in path {
        places = places
            .into_iter()
            .flat_map(|(from, to)| boxes(bytes, from, to))
            .filter(|(found, _, _)| found == *name)
            .map(|(_, from, to)| (from, to))
            .collect();
    }
    places
}

fn mp4_scale(piece: &[u8]) -> Option<u32> {
    let (from, to) = *inside(piece, &[b"moov", b"trak", b"mdia", b"mdhd"]).first()?;
    let at = from + if *piece.get(from)? == 1 { 20 } else { 12 };
    let scale = piece.get(at..at + 4).filter(|_| at + 4 <= to)?;
    Some(u32::from_be_bytes(scale.try_into().ok()?)).filter(|scale| *scale > 0)
}

/// Where each fragment's start time is, and whether it has 8 bytes.
fn mp4_times(piece: &[u8]) -> Vec<(usize, bool)> {
    inside(piece, &[b"moof", b"traf", b"tfdt"])
        .into_iter()
        .filter_map(|(from, to)| {
            let long = *piece.get(from)? == 1;
            (from + if long { 12 } else { 8 } <= to).then_some((from + 4, long))
        })
        .collect()
}

/// When an MP4 piece starts, in seconds. Its first few kilobytes are enough.
pub fn mp4_time(piece: &[u8]) -> Option<f64> {
    let scale = mp4_scale(piece)?;
    let (at, long) = *mp4_times(piece).first()?;
    let time = if long {
        u64::from_be_bytes(piece[at..at + 8].try_into().ok()?)
    } else {
        u64::from(u32::from_be_bytes(piece[at..at + 4].try_into().ok()?))
    };
    Some(time as f64 / f64::from(scale))
}

/// Moves an MP4 piece `earlier` seconds, not before 0. Whether it could.
pub fn move_mp4(piece: &mut [u8], earlier: f64) -> bool {
    let Some(scale) = mp4_scale(piece) else {
        return false;
    };
    let ticks = (earlier * f64::from(scale)).round() as i128;
    let times = mp4_times(piece);
    for (at, long) in &times {
        if *long {
            let field: &mut [u8] = &mut piece[*at..at + 8];
            let time = u64::from_be_bytes((&*field).try_into().unwrap_or_default());
            let moved = u64::try_from(i128::from(time) - ticks).unwrap_or(0);
            field.copy_from_slice(&moved.to_be_bytes());
        } else {
            let field: &mut [u8] = &mut piece[*at..at + 4];
            let time = u32::from_be_bytes((&*field).try_into().unwrap_or_default());
            let moved = u32::try_from(i128::from(time) - ticks).unwrap_or(0);
            field.copy_from_slice(&moved.to_be_bytes());
        }
    }
    !times.is_empty()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A piece with one picture shown at `time` and decoded 3000 ticks
    /// before, with a clock.
    pub fn ts_piece(time: u64) -> Vec<u8> {
        let mut packet = vec![0x47, 0x41, 0x00, 0x30, 7, 0x10, 0, 0, 0, 0, 0x7E, 0];
        packet.extend([0, 0, 1, 0xE0, 0, 0, 0x80, 0xC0, 10]);
        packet.extend([0x31, 0, 1, 0, 1, 0x11, 0, 1, 0, 1]);
        packet.resize(PACKET, 0xFF);
        set_stamp(&mut packet[21..26], time % WRAP);
        set_stamp(&mut packet[26..31], (time + WRAP - 3000) % WRAP);
        let mut piece = vec![0x47, 0x40, 0x00, 0x10];
        piece.resize(PACKET, 0xFF);
        piece.extend(packet);
        piece
    }

    fn mp4_box(name: &[u8; 4], contents: &[u8]) -> Vec<u8> {
        let mut made = (contents.len() as u32 + 8).to_be_bytes().to_vec();
        made.extend(name);
        made.extend(contents);
        made
    }

    /// A piece of a track counted in `scale`, starting at `time`.
    pub fn mp4_piece(scale: u32, time: u64) -> Vec<u8> {
        let mut mdhd = vec![0; 12];
        mdhd.extend(scale.to_be_bytes());
        mdhd.extend([0; 8]);
        let mut tfdt = vec![1, 0, 0, 0];
        tfdt.extend(time.to_be_bytes());
        let moov = mp4_box(b"trak", &mp4_box(b"mdia", &mp4_box(b"mdhd", &mdhd)));
        let mut piece = mp4_box(b"ftyp", b"iso5");
        piece.extend(mp4_box(b"moov", &moov));
        piece.extend(mp4_box(
            b"moof",
            &mp4_box(b"traf", &mp4_box(b"tfdt", &tfdt)),
        ));
        piece.extend(mp4_box(b"mdat", &[7; 32]));
        piece
    }

    #[test]
    fn a_ts_piece_is_moved_with_its_clock() {
        let mut piece = ts_piece(506_565_000);
        assert_eq!(picture_time(&piece), Some(506_565_000));
        let before = piece.clone();
        move_ts(&mut piece, 90_000);
        assert_eq!(picture_time(&piece), Some(506_655_000));
        assert_eq!(stamp(&piece[PACKET + 26..]), 506_652_000, "decoded");
        assert_eq!(piece[PACKET + 8], (90_000_u64 >> 9) as u8, "clock");
        assert_eq!(piece[PACKET + 10] & 0x7F, 0x7E, "nothing else");
        // Back again, around the wrap.
        move_ts(&mut piece, WRAP - 90_000);
        assert_eq!(piece, before);
        assert_eq!(picture_time(&ts_piece(WRAP - 1)), Some(WRAP - 1));
        assert_eq!(picture_time(&[0x47; 100]), None);
    }

    #[test]
    fn an_mp4_piece_tells_its_time_from_its_beginning() {
        let mut piece = mp4_piece(90_000, 1_792_803_012);
        let time = mp4_time(&piece).unwrap();
        assert!((time - 19_920.033_466).abs() < 0.000_01, "{time}");
        assert_eq!(
            mp4_time(&piece[..piece.len() - 20]),
            Some(time),
            "cut short"
        );
        assert!(move_mp4(&mut piece, 19_910.0));
        let moved = mp4_time(&piece).unwrap();
        assert!((moved - 10.033_466).abs() < 0.000_01, "{moved}");
        assert!(move_mp4(&mut piece, 99.0));
        assert_eq!(mp4_time(&piece), Some(0.0));
        assert_eq!(mp4_time(b"<html>not a video</html>"), None);
        assert!(!move_mp4(&mut [0; 4], 1.0));
    }
}
