//! Read only ISO BMFF headers: never load the media data or sample tables.
use crate::{Error, Result};
use grammers_client::media::Attribute;
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    time::Duration,
};

#[derive(Clone, Copy)]
struct Atom {
    start: u64,
    end: u64,
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
impl Atom {
    fn read<const N: usize>(
        &self,
        file: &mut (impl Read + Seek),
        offset: u64,
    ) -> io::Result<[u8; N]> {
        if offset.saturating_add(N as u64) > self.end - self.start {
            return Err(invalid());
        }
        file.seek(SeekFrom::Start(self.start + offset))?;
        let mut buf = [0; N];
        file.read_exact(&mut buf)?;
        Ok(buf)
    }

    fn find(&mut self, file: &mut (impl Read + Seek), name: &[u8; 4]) -> io::Result<Atom> {
        while self.start < self.end {
            let len = u32::from_be_bytes(self.read(file, 0)?);
            let tag = self.read::<4>(file, 4)?;
            let (size, header) = match len {
                0 => (self.end - self.start, 8),
                1 => (u64::from_be_bytes(self.read(file, 8)?), 16),
                n => (u64::from(n), 8),
            };
            if size < header || size > self.end - self.start {
                return Err(invalid());
            }
            let child = Atom {
                start: self.start + header,
                end: self.start + size,
            };
            self.start = child.end;
            if &tag == name {
                return Ok(child);
            }
        }
        Err(invalid())
    }
}

fn parse(file: &mut (impl Read + Seek)) -> io::Result<Attribute> {
    let mut root = Atom {
        start: 0,
        end: file.seek(SeekFrom::End(0))?,
    };
    let mut movie = root.find(file, b"moov")?;
    let mut headers = movie;
    let mvhd = headers.find(file, b"mvhd")?;
    let (scale, ticks) = match mvhd.read::<1>(file, 0)? {
        [0] => (
            u32::from_be_bytes(mvhd.read(file, 12)?),
            u64::from(u32::from_be_bytes(mvhd.read(file, 16)?)),
        ),
        [1] => (
            u32::from_be_bytes(mvhd.read(file, 20)?),
            u64::from_be_bytes(mvhd.read(file, 24)?),
        ),
        _ => return Err(invalid()),
    };
    if scale == 0 || ticks == 0 || ticks == u64::MAX || ticks == u64::from(u32::MAX) {
        return Err(invalid());
    }
    let scale = u64::from(scale);
    let nanos = (ticks % scale) * 1_000_000_000 / scale;
    let duration = Duration::new(ticks / scale, u32::try_from(nanos).map_err(|_| invalid())?);
    loop {
        let mut track = movie.find(file, b"trak")?;
        let mut headers = track;
        let mut media = headers.find(file, b"mdia")?;
        if &media.find(file, b"hdlr")?.read::<4>(file, 8)? != b"vide" {
            continue;
        }
        let header = track.find(file, b"tkhd")?;
        let matrix = match header.read::<1>(file, 0)? {
            [0] => 40,
            [1] => 52,
            _ => return Err(invalid()),
        };
        let mut w = i32::from(u16::from_be_bytes(header.read(file, matrix + 36)?));
        let mut h = i32::from(u16::from_be_bytes(header.read(file, matrix + 40)?));
        if w == 0 || h == 0 {
            return Err(invalid());
        }
        // For portrait recordings the track matrix, not the coded frame, sets orientation.
        let a = i32::from_be_bytes(header.read(file, matrix)?);
        let b = i32::from_be_bytes(header.read(file, matrix + 4)?);
        if b.unsigned_abs() > a.unsigned_abs() {
            std::mem::swap(&mut w, &mut h)
        }
        return Ok(Attribute::Video {
            round_message: false,
            supports_streaming: true,
            duration,
            w,
            h,
        });
    }
}
pub fn attribute(path: &str) -> Result<Attribute> {
    let mut file = File::open(path)?;
    parse(&mut file).map_err(|_| {
        Error::new(
            "invalid_video",
            "Cannot determine MP4 duration and frame size. Use a finalized video file.",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    fn atom(tag: &[u8], data: &[u8]) -> Vec<u8> {
        [
            &u32::try_from(data.len() + 8).unwrap().to_be_bytes()[..],
            tag,
            data,
        ]
        .concat()
    }
    #[test]
    fn seek_past_media_and_audio_to_rotated_video() {
        let track = |kind: &[u8]| {
            let mut tkhd = [0u8; 96];
            tkhd[0] = 1;
            tkhd[56..60].copy_from_slice(&65536i32.to_be_bytes());
            tkhd[88..90].copy_from_slice(&1920u16.to_be_bytes());
            tkhd[92..94].copy_from_slice(&1080u16.to_be_bytes());
            let handler = atom(b"hdlr", &[&[0u8; 8][..], kind].concat());
            atom(
                b"trak",
                &[atom(b"tkhd", &tkhd), atom(b"mdia", &handler)].concat(),
            )
        };
        let mut mvhd = [0u8; 20];
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
        mvhd[16..].copy_from_slice(&1250u32.to_be_bytes());
        let moov = atom(
            b"moov",
            &[atom(b"mvhd", &mvhd), track(b"soun"), track(b"vide")].concat(),
        );
        let mut data = [atom(b"mdat", &[1; 512]), moov].concat();
        let Attribute::Video { w, h, duration, .. } = parse(&mut Cursor::new(&data)).unwrap()
        else {
            panic!()
        };
        assert_eq!((w, h, duration.as_millis()), (1080, 1920, 1250));
        data.pop();
        assert!(parse(&mut Cursor::new(data)).is_err());
        assert!(
            parse(&mut Cursor::new(
                b"\0\0\0\x01moov\xff\xff\xff\xff\xff\xff\xff\xff"
            ))
            .is_err()
        );
    }
}
