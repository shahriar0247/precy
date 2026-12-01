//! Minimal single-track, non-seek-indexed Matroska writer for native H.264.
//! Mapping: https://www.matroska.org/technical/codec_specs.html#v_mpeg4isoavc
//! Elements: https://www.matroska.org/technical/elements.html
use std::io::{self, Seek, SeekFrom, Write};
fn element(id: &[u8], data: &[u8]) -> Vec<u8> {
    let length = data.len() as u64;
    let count = (1..=8)
        .find(|count| length < (1u64 << (7 * count)) - 1)
        .unwrap();
    let encoded = length | (1u64 << (7 * count));
    let mut result = id.to_vec();
    result.extend_from_slice(&encoded.to_be_bytes()[8 - count..]);
    result.extend_from_slice(data);
    result
}
fn uint(id: &[u8], value: u64) -> Vec<u8> {
    let bytes = value.to_be_bytes();
    let start = bytes.iter().position(|byte| *byte != 0).unwrap_or(7);
    element(id, &bytes[start..])
}
fn nals(data: &[u8]) -> Result<Vec<&[u8]>, String> {
    let mut positions = Vec::new();
    let mut index = 0;
    while index + 3 <= data.len() {
        let prefix = if data[index..].starts_with(&[0, 0, 0, 1]) {
            4
        } else if data[index..].starts_with(&[0, 0, 1]) {
            3
        } else {
            index += 1;
            continue;
        };
        positions.push((index, index + prefix));
        index += prefix;
    }
    if positions.is_empty() {
        return Err("Recording received an invalid H.264 frame".into());
    }
    let mut result = Vec::new();
    for (index, (_, start)) in positions.iter().enumerate() {
        let end = positions
            .get(index + 1)
            .map(|item| item.0)
            .unwrap_or(data.len());
        if *start < end {
            result.push(&data[*start..end]);
        }
    }
    Ok(result)
}
pub struct Mux {
    duration_position: u64,
    last_ms: u64,
    began: u64,
    frames: u64,
    fps: u32,
    width: u32,
    height: u32,
}
impl Mux {
    pub fn new(
        data: &[u8],
        width: u32,
        height: u32,
        fps: u32,
        captured: u64,
    ) -> Result<(Self, Vec<u8>), String> {
        let nals = nals(data)?;
        let sps = nals
            .iter()
            .find(|nal| nal[0] & 31 == 7)
            .ok_or("Recording keyframe has no SPS")?;
        let pps = nals
            .iter()
            .find(|nal| nal[0] & 31 == 8)
            .ok_or("Recording keyframe has no PPS")?;
        if sps.len() < 4 || sps.len() > 65535 || pps.len() > 65535 || width == 0 || height == 0 {
            return Err("Invalid recording codec configuration".into());
        }
        let mut avcc = vec![1, sps[1], sps[2], sps[3], 255, 225];
        avcc.extend_from_slice(&(sps.len() as u16).to_be_bytes());
        avcc.extend_from_slice(sps);
        avcc.push(1);
        avcc.extend_from_slice(&(pps.len() as u16).to_be_bytes());
        avcc.extend_from_slice(pps);
        let mut ebml = Vec::new();
        for (id, value) in [
            (&[0x42, 0x86][..], 1),
            (&[0x42, 0xf7], 1),
            (&[0x42, 0xf2], 4),
            (&[0x42, 0xf3], 8),
            (&[0x42, 0x87], 4),
            (&[0x42, 0x85], 2),
        ] {
            ebml.extend(uint(id, value));
        }
        ebml.extend(element(&[0x42, 0x82], b"matroska"));
        let mut header = element(&[0x1a, 0x45, 0xdf, 0xa3], &ebml);
        header.extend_from_slice(&[
            0x18, 0x53, 0x80, 0x67, 0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        ]);
        let mut info = uint(&[0x2a, 0xd7, 0xb1], 1_000_000);
        info.extend(element(&[0x4d, 0x80], b"Precy"));
        info.extend(element(&[0x57, 0x41], b"Precy"));
        info.extend(element(&[0x44, 0x89], &0f64.to_be_bytes()));
        let encoded_info = element(&[0x15, 0x49, 0xa9, 0x66], &info);
        let duration_position = (header.len() + encoded_info.len() - 8) as u64;
        header.extend(encoded_info);
        let mut track = uint(&[0xd7], 1);
        track.extend(uint(&[0x73, 0xc5], 1));
        track.extend(uint(&[0x83], 1));
        track.extend(uint(&[0x9c], 0));
        track.extend(element(&[0x86], b"V_MPEG4/ISO/AVC"));
        track.extend(element(&[0x63, 0xa2], &avcc));
        track.extend(uint(&[0x23, 0xe3, 0x83], 1_000_000_000 / fps.max(1) as u64));
        let mut video = uint(&[0xb0], width as u64);
        video.extend(uint(&[0xba], height as u64));
        track.extend(element(&[0xe0], &video));
        header.extend(element(
            &[0x16, 0x54, 0xae, 0x6b],
            &element(&[0xae], &track),
        ));
        Ok((
            Self {
                began: captured,
                duration_position,
                last_ms: 0,
                frames: 0,
                fps: fps.max(1),
                width,
                height,
            },
            header,
        ))
    }
    pub fn finish(&self, writer: &mut (impl Write + Seek)) -> std::io::Result<()> {
        let end = writer.stream_position()?;
        writer.seek(SeekFrom::Start(self.duration_position))?;
        writer.write_all(&(self.last_ms as f64 + 1000.0 / self.fps as f64).to_be_bytes())?;
        writer.seek(SeekFrom::Start(end))?;
        Ok(())
    }
    pub fn write(
        &mut self,
        writer: &mut impl Write,
        data: &[u8],
        key: bool,
        captured: u64,
        width: u32,
        height: u32,
    ) -> Result<usize, String> {
        if width != self.width || height != self.height {
            return Err("Recording stopped because the stream resolution changed".into());
        }
        let timestamp = if captured > 0 && self.began > 0 {
            captured.saturating_sub(self.began) / 1000
        } else {
            self.frames * 1000 / self.fps as u64
        };
        let timestamp = timestamp.max(self.last_ms);
        self.last_ms = timestamp;
        self.frames += 1;
        let mut block = vec![0x81, 0, 0, if key { 0x80 } else { 0 }];
        for nal in nals(data)? {
            block.extend_from_slice(&(nal.len() as u32).to_be_bytes());
            block.extend_from_slice(nal);
        }
        let mut cluster = uint(&[0xe7], timestamp);
        cluster.extend(element(&[0xa3], &block));
        let bytes = element(&[0x1f, 0x43, 0xb6, 0x75], &cluster);
        writer
            .write_all(&bytes)
            .map_err(|error: io::Error| error.to_string())?;
        Ok(bytes.len())
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn empty_or_malformed_configuration_is_rejected() {
        assert!(super::Mux::new(&[0, 0, 1, 0x65, 1], 1280, 720, 60, 0).is_err());
        assert!(super::nals(&[1, 2, 3]).is_err());
    }
}
