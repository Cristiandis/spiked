//! Port of mocktail's ETC1 sky texture transcoder. Converts bundled ETC1 KTX1
//! sky textures to BC1 when the Vulkan driver lacks ETC1 support.
//!
//! Derived from Mocktail (https://github.com/komaruworld/mocktail),
//! Copyright 2026 komaruworld, under the Apache License, Version 2.0.
//! See NOTICE and LICENSES/Apache-2.0.txt. Changed for the Switch port.

use nxrs::alloc::vec::Vec;

const KTX1_LITTLE_ENDIAN: u32 = 0x04030201;
const GL_ETC1_RGB8_OES: u32 = 0x00008d64;
const GL_COMPRESSED_RGB_S3TC_DXT1: u32 = 0x000083f0;
const GL_RGB: u32 = 0x00001907;
const MAX_SKY_TEXTURE_SIZE: usize = 16 * 1024 * 1024;
const KTX1_IDENTIFIER: [u8; 12] = [
    0xab, 0x4b, 0x54, 0x58, 0x20, 0x31, 0x31, 0xbb, 0x0d, 0x0a, 0x1a, 0x0a,
];

#[derive(Clone, Copy)]
struct Rgb {
    r: u8,
    g: u8,
    b: u8,
}

fn clamp_byte(value: i32) -> u8 {
    if value < 0 {
        0
    } else if value > 255 {
        255
    } else {
        value as u8
    }
}

fn apply_modifier(color: &[u8; 3], modifier: i32) -> Rgb {
    Rgb {
        r: clamp_byte(color[0] as i32 + modifier),
        g: clamp_byte(color[1] as i32 + modifier),
        b: clamp_byte(color[2] as i32 + modifier),
    }
}

fn sign_extend3(value: u8) -> i32 {
    if value & 4 != 0 {
        value as i32 - 8
    } else {
        value as i32
    }
}

fn expand4(value: u8) -> u8 {
    (value << 4) | value
}

fn expand5(value: i32) -> u8 {
    ((value << 3) | (value >> 2)) as u8
}

fn decode_etc1_rgb_block(data: &[u8], output: &mut [Rgb; 16]) {
    const WRITE_ORDER: [usize; 16] = [0, 4, 8, 12, 1, 5, 9, 13, 2, 6, 10, 14, 3, 7, 11, 15];
    const MODIFIER: [[u8; 2]; 8] = [
        [2, 8],
        [5, 17],
        [9, 29],
        [13, 42],
        [18, 60],
        [24, 80],
        [33, 106],
        [47, 183],
    ];
    const SUBBLOCK: [[u8; 16]; 2] = [
        [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1],
        [0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1],
    ];

    let mut color = [[0u8; 3], [0u8; 3]];
    if data[3] & 2 != 0 {
        for channel in 0..3usize {
            let base = data[channel] >> 3;
            color[0][channel] = expand5(base as i32);
            color[1][channel] = expand5(base as i32 + sign_extend3(data[channel] & 7));
        }
    } else {
        for channel in 0..3usize {
            color[0][channel] = expand4(data[channel] >> 4);
            color[1][channel] = expand4(data[channel] & 15);
        }
    }

    let low_indices = u16::from_le_bytes([data[7], data[6]]);
    let high_indices = u16::from_le_bytes([data[5], data[4]]);
    let code = [data[3] >> 5, (data[3] >> 2) & 7];
    let subblock = &SUBBLOCK[(data[3] & 1) as usize];

    let mut low = low_indices;
    let mut high = high_indices;
    for pixel in 0..16usize {
        let side = subblock[pixel] as usize;
        let modifier = MODIFIER[code[side] as usize][(low & 1) as usize] as i32;
        let signed_modifier = if high & 1 != 0 { -modifier } else { modifier };
        output[WRITE_ORDER[pixel]] = apply_modifier(&color[side], signed_modifier);
        low >>= 1;
        high >>= 1;
    }
}

fn pack_rgb565(color: Rgb) -> u16 {
    ((color.r as u16 >> 3) << 11) | ((color.g as u16 >> 2) << 5) | (color.b as u16 >> 3)
}

fn unpack_rgb565(color: u16) -> Rgb {
    let r = ((color >> 11) & 31) as u8;
    let g = ((color >> 5) & 63) as u8;
    let b = (color & 31) as u8;
    Rgb {
        r: (r << 3) | (r >> 2),
        g: (g << 2) | (g >> 4),
        b: (b << 3) | (b >> 2),
    }
}

fn read_le32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn write_le32(bytes: &mut [u8], value: u32) {
    let v = value.to_le_bytes();
    bytes[0] = v[0];
    bytes[1] = v[1];
    bytes[2] = v[2];
    bytes[3] = v[3];
}

fn convert_etc1_rgb_block_to_bc1(etc1: &[u8], bc1: &mut [u8]) {
    let mut pixels = [Rgb { r: 0, g: 0, b: 0 }; 16];
    decode_etc1_rgb_block(etc1, &mut pixels);

    let mut minimum = pixels[0];
    let mut maximum = pixels[0];
    for pixel in &pixels {
        minimum.r = minimum.r.min(pixel.r);
        minimum.g = minimum.g.min(pixel.g);
        minimum.b = minimum.b.min(pixel.b);
        maximum.r = maximum.r.max(pixel.r);
        maximum.g = maximum.g.max(pixel.g);
        maximum.b = maximum.b.max(pixel.b);
    }
    let inset_r = (maximum.r - minimum.r) / 16;
    let inset_g = (maximum.g - minimum.g) / 16;
    let inset_b = (maximum.b - minimum.b) / 16;
    minimum = Rgb {
        r: minimum.r + inset_r,
        g: minimum.g + inset_g,
        b: minimum.b + inset_b,
    };
    maximum = Rgb {
        r: maximum.r - inset_r,
        g: maximum.g - inset_g,
        b: maximum.b - inset_b,
    };

    let mut endpoint0 = pack_rgb565(maximum);
    let mut endpoint1 = pack_rgb565(minimum);
    let uniform = endpoint0 == endpoint1;
    if endpoint0 < endpoint1 {
        core::mem::swap(&mut endpoint0, &mut endpoint1);
    }
    let indices: u32 = if uniform {
        if endpoint0 < u16::MAX {
            endpoint0 += 1;
            // Every pixel matches `endpoint1` (palette index 1).
            0x5555_5555
        } else {
            endpoint1 -= 1;
            // Every pixel matches `endpoint0` (palette index 0).
            0
        }
    } else {
        let color0 = unpack_rgb565(endpoint0);
        let color1 = unpack_rgb565(endpoint1);
        let p0 = [color0.r as i32, color0.g as i32, color0.b as i32];
        let p1 = [color1.r as i32, color1.g as i32, color1.b as i32];
        let p2 = [
            (2 * p0[0] + p1[0] + 1) / 3,
            (2 * p0[1] + p1[1] + 1) / 3,
            (2 * p0[2] + p1[2] + 1) / 3,
        ];
        let p3 = [
            (p0[0] + 2 * p1[0] + 1) / 3,
            (p0[1] + 2 * p1[1] + 1) / 3,
            (p0[2] + 2 * p1[2] + 1) / 3,
        ];

        #[inline(always)]
        fn dist(r: i32, g: i32, b: i32, c: [i32; 3]) -> i32 {
            let dr = r - c[0];
            let dg = g - c[1];
            let db = b - c[2];
            dr * dr + dg * dg + db * db
        }

        let mut acc: u32 = 0;
        for (pixel_index, pixel) in pixels.iter().enumerate() {
            let (r, g, b) = (pixel.r as i32, pixel.g as i32, pixel.b as i32);
            let d0 = dist(r, g, b, p0);
            let d1 = dist(r, g, b, p1);
            let d2 = dist(r, g, b, p2);
            let d3 = dist(r, g, b, p3);
            let mut best_d = d0;
            let mut best_i = 0u32;
            if d1 < best_d {
                best_d = d1;
                best_i = 1;
            }
            if d2 < best_d {
                best_d = d2;
                best_i = 2;
            }
            if d3 < best_d {
                best_i = 3;
            }
            acc |= best_i << (pixel_index * 2);
        }
        acc
    };

    bc1[0] = endpoint0 as u8;
    bc1[1] = (endpoint0 >> 8) as u8;
    bc1[2] = endpoint1 as u8;
    bc1[3] = (endpoint1 >> 8) as u8;
    write_le32(&mut bc1[4..8], indices);
}

fn transcode_ktx1_etc1(file: &mut Vec<u8>) -> bool {
    const HEADER_SIZE: usize = 64;
    if file.len() < HEADER_SIZE {
        return false;
    }
    if file[0..12] != KTX1_IDENTIFIER {
        return false;
    }
    if read_le32(&file[12..16]) != KTX1_LITTLE_ENDIAN {
        return false;
    }
    if read_le32(&file[16..20]) != 0
        || read_le32(&file[20..24]) != 1
        || read_le32(&file[24..28]) != 0
        || read_le32(&file[28..32]) != GL_ETC1_RGB8_OES
        || read_le32(&file[32..36]) != GL_RGB
    {
        return false;
    }

    let width = read_le32(&file[36..40]);
    let height = read_le32(&file[40..44]);
    let depth = read_le32(&file[44..48]);
    let array_elements = read_le32(&file[48..52]);
    let faces = read_le32(&file[52..56]);
    let mip_levels = read_le32(&file[56..60]);
    let key_value_bytes = read_le32(&file[60..64]) as usize;

    if width == 0
        || height == 0
        || depth != 0
        || array_elements != 0
        || faces != 1
        || mip_levels == 0
        || mip_levels > 32
        || key_value_bytes > file.len() - HEADER_SIZE
    {
        return false;
    }

    let mut offset = HEADER_SIZE + key_value_bytes;
    let mut mip_width = width;
    let mut mip_height = height;
    for _level in 0..mip_levels {
        if offset > file.len() || file.len() - offset < 4 {
            return false;
        }
        let image_size = read_le32(&file[offset..offset + 4]) as usize;
        offset += 4;
        let block_count = ((mip_width + 3) / 4) as usize * ((mip_height + 3) / 4) as usize;
        let expected_size = block_count * 8;
        if image_size != expected_size || image_size > file.len() - offset {
            return false;
        }
        for block in file[offset..offset + image_size].chunks_exact_mut(8) {
            let mut etc1 = [0u8; 8];
            etc1.copy_from_slice(block);
            convert_etc1_rgb_block_to_bc1(&etc1, block);
        }
        offset += image_size;
        let padding = (4 - image_size % 4) % 4;
        if padding > file.len() - offset {
            return false;
        }
        offset += padding;
        mip_width = (mip_width / 2).max(1);
        mip_height = (mip_height / 2).max(1);
    }

    write_le32(&mut file[28..32], GL_COMPRESSED_RGB_S3TC_DXT1);
    true
}

pub fn is_bundled_sky_texture(path: &str) -> bool {
    const SKY_DIRECTORY: &str = "/assets/android/textures/sky/";
    if !path.contains(SKY_DIRECTORY) {
        return false;
    }
    path.len() >= 4 && path.ends_with(".tex")
}

pub fn transcode_etc1_sky_texture_for_vulkan(path: &str, data: &mut Vec<u8>) -> bool {
    if !is_bundled_sky_texture(path) || data.is_empty() || data.len() > MAX_SKY_TEXTURE_SIZE {
        return false;
    }
    if !transcode_ktx1_etc1(data) {
        return false;
    }
    let _ = path;
    true
}
