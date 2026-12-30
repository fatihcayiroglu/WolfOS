//! Pictures of every kind WolfOS reads, for programs that show them: `view`
//! (ADR-0440) and `browse` (ADR-0538). The program has the readers of
//! `model/src` at its root.
use alloc::{boxed::Box, vec::Vec};

use crate::{bmp, deflate, jpeg, png};

/// `count` zeroes, or why not.
pub fn room<T: Clone + Default>(count: usize) -> Result<Vec<T>, &'static str> {
    let mut room = Vec::new();
    room.try_reserve_exact(count).map_err(|_| "too large for a program's memory")?;
    room.resize(count, T::default());
    Ok(room)
}

/// A checked file of a known kind.
pub enum Picture<'a> {
    Bmp(bmp::Picture<'a>),
    Png(png::Picture<'a>),
    Jpeg(jpeg::Picture<'a>),
}

pub const DAMAGED: &str = "damaged";
pub const UNKNOWN: &str = "of a kind not supported";

impl<'a> Picture<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, &'static str> {
        match bmp::Picture::parse(bytes) {
            Err(bmp::Error::NotBmp) => {}
            Err(bmp::Error::Damaged) => return Err(DAMAGED),
            Err(bmp::Error::Unsupported) => return Err(UNKNOWN),
            Ok(picture) => return Ok(Self::Bmp(picture)),
        }
        match png::Picture::parse(bytes) {
            Err(png::Error::NotPng) => {}
            Err(png::Error::Unsupported) => return Err(UNKNOWN),
            Err(_) => return Err(DAMAGED),
            Ok(picture) => return Ok(Self::Png(picture)),
        }
        match jpeg::Picture::parse(bytes) {
            Err(jpeg::Error::NotJpeg) => Err("not a BMP, PNG or JPEG picture"),
            Err(jpeg::Error::Unsupported) => Err(UNKNOWN),
            Err(_) => Err(DAMAGED),
            Ok(picture) => Ok(Self::Jpeg(picture)),
        }
    }

    pub fn size(&self) -> (u32, u32) {
        match self {
            Self::Bmp(p) => (p.width, p.height),
            Self::Png(p) => (p.width, p.height),
            Self::Jpeg(p) => (p.width, p.height),
        }
    }

    /// Each row of pixels from the top, while `each` wants more.
    pub fn rows(&self, mut each: impl FnMut(u32, &[u32]) -> bool) -> Result<(), &'static str> {
        match self {
            Self::Bmp(p) => {
                let mut line = room(p.width as usize)?;
                for y in 0..p.height {
                    for (x, pixel) in (0..).zip(line.iter_mut()) {
                        *pixel = p.pixel(x, y) | 0xff00_0000;
                    }
                    if !each(y, &line) {
                        break;
                    }
                }
                Ok(())
            }
            Self::Png(p) => {
                let mut window = room::<u8>(deflate::WINDOW)?;
                let window = window.first_chunk_mut().ok_or(DAMAGED)?;
                match p.rows(window, &mut room(p.work())?, &mut room(p.kept())?, each) {
                    Ok(()) | Err(png::Error::Stopped) => Ok(()),
                    Err(_) => Err(DAMAGED),
                }
            }
            Self::Jpeg(p) => {
                let mut work = Box::new(jpeg::Work::EMPTY);
                let line = &mut room(p.width as usize)?;
                match p.rows(&mut work, &mut room(p.coefficients())?, &mut room(p.samples())?, line, each) {
                    Ok(()) | Err(jpeg::Error::Stopped) => Ok(()),
                    Err(jpeg::Error::Unsupported) => Err(UNKNOWN),
                    Err(_) => Err(DAMAGED),
                }
            }
        }
    }
}
