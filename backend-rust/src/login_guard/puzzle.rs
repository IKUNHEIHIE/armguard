//! A small raster scene and a transparent jigsaw piece. The cutout position
//! never appears as a layout attribute, path, or image metadata.
use base64::{engine::general_purpose::STANDARD, Engine};
use flate2::{write::ZlibEncoder, Compression};
use rand_core::{OsRng, RngCore};
use std::io::{self, Write};

const WIDTH: i32 = 288;
const HEIGHT: i32 = 104;
const PIECE: i32 = 48;

fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], value: &[u8]) {
    png.extend((value.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend(kind);
    png.extend(value);
    png.extend(crc32fast::hash(&png[start..]).to_be_bytes());
}
fn encode(width: i32, pixels: &[u8]) -> io::Result<String> {
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = width.to_be_bytes().to_vec();
    header.extend(HEIGHT.to_be_bytes());
    header.extend([8, 6, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &header);
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(pixels)?;
    chunk(&mut png, b"IDAT", &encoder.finish()?);
    chunk(&mut png, b"IEND", &[]);
    Ok(format!("data:image/png;base64,{}", STANDARD.encode(png)))
}

fn inside(x: i32, y: i32) -> bool {
    let circle = |a: i32, b: i32| (x - a).pow(2) + (y - b).pow(2) <= 36;
    ((x.abs() <= 16 && y.abs() <= 16) || circle(0, -17) || circle(17, 0)) && !circle(-16, 0)
}

pub(super) fn generate() -> io::Result<(i32, (String, String))> {
    let random = |n| (OsRng.next_u32() % n) as i32;
    let target = 62 + random(175);
    let top = 32 + random(44);
    let sun = 32 + random(218);
    let shift = random(80);
    let mut board = Vec::with_capacity((WIDTH * 4 + 1) as usize * HEIGHT as usize);
    let mut piece = Vec::with_capacity((PIECE * 4 + 1) as usize * HEIGHT as usize);
    for y in 0..HEIGHT {
        board.push(0);
        piece.push(0);
        for x in 0..WIDTH {
            let hill = |s: i32, span: i32| ((x + s) % (2 * span) - span).abs();
            let mut color = if y > 76 + hill(shift, 65) / 4 {
                [24, 120, 114, 255]
            } else if y > 49 + hill(shift + 68, 93) / 3 {
                [61, 178, 153, 255]
            } else if y > 32 + hill(shift, 53) * 2 / 3 {
                [87, 136, 210, 255]
            } else if (x - sun).pow(2) + (y - 26).pow(2) < 17 * 17 {
                [255, 210, 88, 255]
            } else {
                [122 + y as u8, 183 + (y / 2) as u8, 250, 255]
            };
            if y > 88 && (x * 17 + y * 31 + shift) % 101 < 3 {
                color = [255, 222, 122, 255]
            }
            let tile = |dx, dy| {
                if !inside(dx, dy) {
                    return None;
                }
                let edge = [(-1, 0), (1, 0), (0, -1), (0, 1)]
                    .iter()
                    .any(|(a, b)| !inside(dx + a, dy + b));
                Some(if edge { [255, 255, 255, 255] } else { color })
            };
            let (dx, dy) = (x - target - PIECE / 2, y - top);
            if (0..PIECE).contains(&(x - target)) {
                piece.extend(tile(dx, dy).unwrap_or([0; 4]));
            }
            if let Some(p) = tile(dx, dy) {
                color = if p[0] == 255 && p[1] == 255 {
                    p
                } else {
                    [color[0] / 3, color[1] / 3, color[2] / 3, 255]
                };
            }
            board.extend(color);
        }
    }
    Ok((target, (encode(WIDTH, &board)?, encode(PIECE, &piece)?)))
}
