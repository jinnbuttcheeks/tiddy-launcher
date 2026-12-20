//! How Tiddy asks for its graphics device.
//!
//! wgpu's defaults suit a game, not a sliver that sits on screen beside one.
//! Measured on a Radeon RX 7900 XT, they hold about 170 MB of video memory
//! before anything is drawn: a 128 MB first memory block, which the
//! allocator never gives back, and a descriptor heap with room for a million
//! texture and buffer views, about 30 MB. Tiddy draws a few hundred small
//! pictures at most, so it asks for small blocks and a heap of a size it
//! can actually fill. Neither changes what is drawn or how fast.

use std::ops::Range;

use eframe::wgpu;

const MB: u64 = 1024 * 1024;

/// The sizes of the memory blocks that textures and buffers are placed in.
/// The first is the smallest the allocator allows and is kept for the life
/// of the program; later ones double up to the end of the range and are
/// given back once empty. A small top size keeps a single picture or
/// buffer that outlives its neighbours from holding a large block.
/// Anything larger than a block gets a block of its own.
pub const BLOCK_SIZES: Range<u64> = 4 * MB..8 * MB;

/// How many texture and buffer views the device can hold at once. Every
/// picture egui draws takes one, so this is far more than the Library's
/// covers and the apps' icons together, at 32 bytes each.
pub const VIEWS: u32 = 65_536;

/// The largest texture side. egui's own default, which lets the font atlas
/// be as wide as a 4K display needs.
pub const MAX_TEXTURE_SIDE: u32 = 8192;

/// The device Tiddy asks for: egui's default limits with fewer views, and
/// small memory blocks.
pub fn device_descriptor() -> wgpu::DeviceDescriptor<'static> {
    wgpu::DeviceDescriptor {
        label: Some("egui wgpu device"),
        required_limits: wgpu::Limits {
            max_texture_dimension_2d: MAX_TEXTURE_SIDE,
            max_non_sampler_bindings: VIEWS,
            ..wgpu::Limits::default()
        },
        memory_hints: wgpu::MemoryHints::Manual {
            suballocated_device_memory_block_size: BLOCK_SIZES,
        },
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_device_asks_for_small_memory_blocks() {
        match device_descriptor().memory_hints {
            wgpu::MemoryHints::Manual {
                suballocated_device_memory_block_size: sizes,
            } => {
                // The allocator works in steps of 4 MB from 4 MB up.
                assert_eq!(sizes, BLOCK_SIZES);
                assert!(sizes.start >= 4 * MB && sizes.start % (4 * MB) == 0);
                assert!(sizes.end >= sizes.start && sizes.end % (4 * MB) == 0);
                assert!(sizes.end <= 16 * MB);
            }
            other => panic!("expected manual block sizes, got {other:?}"),
        }
    }

    #[test]
    fn the_device_keeps_egui_limits_but_fewer_views() {
        let limits = device_descriptor().required_limits;
        assert_eq!(limits.max_non_sampler_bindings, VIEWS);
        assert!(VIEWS < wgpu::Limits::default().max_non_sampler_bindings);
        assert_eq!(limits.max_texture_dimension_2d, MAX_TEXTURE_SIDE);
        // Everything else is as egui would ask for it.
        let rest = wgpu::Limits {
            max_non_sampler_bindings: wgpu::Limits::default().max_non_sampler_bindings,
            max_texture_dimension_2d: wgpu::Limits::default().max_texture_dimension_2d,
            ..limits
        };
        assert_eq!(rest, wgpu::Limits::default());
    }

    #[test]
    fn there_is_room_for_far_more_pictures_than_tiddy_draws() {
        // A thousand covers and a thousand icons, each with a view.
        assert!(VIEWS >= 2_000 * 8);
    }
}
