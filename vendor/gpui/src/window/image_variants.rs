use crate::{
    AtlasTextureId, AtlasTile, DevicePixels, ImageId, PlatformAtlas, PolychromeSprite,
    RenderImageParams, Size, TileId,
};
use collections::{FxHashMap, FxHashSet};

const UNDRAWN_FRAMES_BEFORE_EVICTION: u64 = 3;

#[derive(Default)]
pub(crate) struct ImageVariants {
    frame: u64,
    variants: FxHashMap<RenderImageParams, Variant>,
}

struct Variant {
    tile: AtlasTile,
    last_drawn: u64,
}

impl ImageVariants {
    pub(crate) fn painted(&mut self, params: RenderImageParams, tile: AtlasTile) {
        self.variants.insert(
            params,
            Variant {
                tile,
                last_drawn: self.frame,
            },
        );
    }

    pub(crate) fn finish_frame(&mut self, sprites: &[PolychromeSprite], atlas: &dyn PlatformAtlas) {
        let frame = self.frame;
        self.frame += 1;
        if self.variants.is_empty() {
            return;
        }
        let drawn_tiles: FxHashSet<(AtlasTextureId, TileId)> = sprites
            .iter()
            .map(|sprite| (sprite.tile.texture_id, sprite.tile.tile_id))
            .collect();
        let drawn_images: FxHashSet<(ImageId, Option<Size<DevicePixels>>)> = self
            .variants
            .iter()
            .filter(|(_, variant)| {
                drawn_tiles.contains(&(variant.tile.texture_id, variant.tile.tile_id))
            })
            .map(|(params, _)| (params.image_id, params.drawn_size))
            .collect();
        self.variants.retain(|params, variant| {
            if drawn_images.contains(&(params.image_id, params.drawn_size)) {
                variant.last_drawn = frame;
            }
            let keep = frame - variant.last_drawn < UNDRAWN_FRAMES_BEFORE_EVICTION;
            if !keep {
                atlas.remove(&params.clone().into());
            }
            keep
        });
    }

    pub(crate) fn drop_image(&mut self, image_id: ImageId, atlas: &dyn PlatformAtlas) {
        self.variants.retain(|params, _| {
            let keep = params.image_id != image_id;
            if !keep {
                atlas.remove(&params.clone().into());
            }
            keep
        });
    }
}
