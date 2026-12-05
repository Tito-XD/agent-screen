//! Shared-palette delta GIFs for stock firmware's 50 KB upload budget.
use anyhow::{ensure, Result};
use image::RgbImage;
use std::{borrow::Cow, collections::HashMap};

pub struct TimedFrame {
    pub image: RgbImage,
    pub delay_ms: u16,
    pub keyframe: bool,
}
pub fn encode(frames: &[TimedFrame], colors: usize) -> Result<Vec<u8>> {
    ensure!(
        !frames.is_empty() && (2..=255).contains(&colors),
        "Invalid stock animation"
    );
    ensure!(
        frames.iter().all(|f| f.image.dimensions() == (240, 240)),
        "Stock animation must be 240×240"
    );
    let sample_count = frames.len().min(4);
    let mut sample = Vec::with_capacity(240 * 240 * 4 * sample_count);
    for i in 0..sample_count {
        for p in frames[i * frames.len() / sample_count].image.pixels() {
            sample.extend_from_slice(&[p[0], p[1], p[2], 255]);
        }
    }
    let exact: std::collections::BTreeSet<[u8; 3]> =
        sample.chunks_exact(4).map(|p| [p[0], p[1], p[2]]).collect();
    let exact_palette = if exact.len() <= colors {
        Some(exact.into_iter().collect::<Vec<_>>())
    } else {
        None
    };
    let quantizer = color_quant::NeuQuant::new(10, colors, &sample);
    let mut palette = if let Some(p) = &exact_palette {
        p.iter().flatten().copied().collect()
    } else {
        quantizer.color_map_rgb()
    };
    palette.resize(768, 0);
    let mut cache = HashMap::new();
    let mut output = Vec::new();
    {
        let mut encoder = gif::Encoder::new(&mut output, 240, 240, &palette)?;
        encoder.set_repeat(gif::Repeat::Infinite)?;
        let mut previous: Option<Vec<u8>> = None;
        for frame in frames {
            let indexed: Vec<u8> = frame
                .image
                .pixels()
                .map(|p| {
                    let key = ((p[0] as u32) << 16) | ((p[1] as u32) << 8) | p[2] as u32;
                    *cache.entry(key).or_insert_with(|| {
                        if let Some(palette) = &exact_palette {
                            palette
                                .iter()
                                .enumerate()
                                .min_by_key(|(_, c)| {
                                    c.iter()
                                        .zip(p.0)
                                        .map(|(a, b)| (*a as i32 - b as i32).pow(2))
                                        .sum::<i32>()
                                })
                                .unwrap()
                                .0 as u8
                        } else {
                            quantizer.index_of(&[p[0], p[1], p[2], 255]) as u8
                        }
                    })
                })
                .collect();
            let (mut left, mut top, mut right, mut bottom) = (240u16, 240u16, 0u16, 0u16);
            if frame.keyframe || previous.is_none() {
                left = 0;
                top = 0;
                right = 240;
                bottom = 240;
            } else {
                let prev = previous.as_ref().unwrap();
                for y in 0..240 {
                    for x in 0..240 {
                        let index = y * 240 + x;
                        if indexed[index] != prev[index] {
                            left = left.min(x as u16);
                            top = top.min(y as u16);
                            right = right.max(x as u16 + 1);
                            bottom = bottom.max(y as u16 + 1);
                        }
                    }
                }
            }
            let transparent = !frame.keyframe && previous.is_some();
            let mut buffer = Vec::new();
            if right <= left || bottom <= top {
                left = 0;
                top = 0;
                right = 1;
                bottom = 1;
                buffer.push(255);
            } else {
                for y in top..bottom {
                    for x in left..right {
                        let at = y as usize * 240 + x as usize;
                        buffer.push(
                            if transparent && previous.as_ref().unwrap()[at] == indexed[at] {
                                255
                            } else {
                                indexed[at]
                            },
                        );
                    }
                }
            }
            let split_hold = frame.keyframe && frame.delay_ms == 5000;
            let record = gif::Frame {
                left,
                top,
                width: right - left,
                height: bottom - top,
                delay: if split_hold {
                    25
                } else {
                    (frame.delay_ms / 10).max(1)
                },
                dispose: gif::DisposalMethod::Keep,
                transparent: if transparent { Some(255) } else { None },
                buffer: Cow::Owned(buffer),
                ..Default::default()
            };
            encoder.write_frame(&record)?;
            if split_hold {
                for _ in 0..19 {
                    encoder.write_frame(&gif::Frame {
                        width: 1,
                        height: 1,
                        delay: 25,
                        dispose: gif::DisposalMethod::Keep,
                        transparent: Some(255),
                        buffer: Cow::Borrowed(&[255]),
                        ..Default::default()
                    })?;
                }
            }
            previous = Some(indexed);
        }
    }
    Ok(output)
}
#[cfg(test)]
mod tests {
    use super::*;
    use image::{AnimationDecoder, Rgb};
    use std::io::Cursor;
    #[test]
    fn delta_gif_preserves_timing_and_unmodified_regions() {
        let first = RgbImage::from_pixel(240, 240, Rgb([10, 10, 10]));
        let mut second = first.clone();
        second.put_pixel(219, 220, Rgb([255, 0, 0]));
        let frames = vec![
            TimedFrame {
                image: first.clone(),
                delay_ms: 250,
                keyframe: true,
            },
            TimedFrame {
                image: first,
                delay_ms: 250,
                keyframe: false,
            },
            TimedFrame {
                image: second,
                delay_ms: 80,
                keyframe: false,
            },
        ];
        let data = encode(&frames, 16).unwrap();
        assert!(data.len() < 50000);
        let decoded = image::codecs::gif::GifDecoder::new(Cursor::new(data))
            .unwrap()
            .into_frames()
            .collect_frames()
            .unwrap();
        assert_eq!(decoded.len(), 3);
        assert_eq!(decoded[0].delay().numer_denom_ms(), (250, 1));
        assert_eq!(decoded[1].buffer(), decoded[0].buffer());
        assert_eq!(
            decoded[2].buffer().get_pixel(1, 1),
            decoded[0].buffer().get_pixel(1, 1)
        );
        assert_ne!(
            decoded[2].buffer().get_pixel(219, 220),
            decoded[0].buffer().get_pixel(219, 220)
        );
    }
    #[test]
    fn carousel_hold_stays_twenty_short_frames() {
        let frame = TimedFrame {
            image: RgbImage::new(240, 240),
            delay_ms: 5000,
            keyframe: true,
        };
        let data = encode(&[frame], 16).unwrap();
        let decoded = image::codecs::gif::GifDecoder::new(Cursor::new(data))
            .unwrap()
            .into_frames()
            .collect_frames()
            .unwrap();
        assert_eq!(decoded.len(), 20);
        assert!(decoded
            .iter()
            .all(|f| f.delay().numer_denom_ms() == (250, 1)));
    }
}
