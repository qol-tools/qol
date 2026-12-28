use std::sync::Arc;

use gpui::{RenderImage, SharedString};
use qol_runtime::Absent;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TileRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl TileRect {
    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub fn center(&self) -> (f32, f32) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }
}

#[derive(Clone)]
pub struct SourceTile {
    pub id: SharedString,
    pub label: SharedString,
    pub caption: Option<SharedString>,
    pub detail: SharedString,
    pub bounds: Option<TileRect>,
    pub icon: Option<Arc<RenderImage>>,
    pub preview: Option<Arc<RenderImage>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupLayout {
    Arranged,
    Grid,
}

#[derive(Clone)]
pub struct SourceGroup {
    pub title: SharedString,
    pub layout: GroupLayout,
    pub tiles: Vec<SourceTile>,
    pub empty: Absent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GridEvent {
    Chose(SharedString),
    Cancelled,
    Selected(Option<SharedString>),
}
