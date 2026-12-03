//! Embedded pictures: listed as image blocks (part names) when enabled, deduplicated and bounded.

use crate::model::Block;
use crate::pkg::{Package, Rels};
use std::collections::HashSet;

pub struct Images {
    pub enabled: bool,
    /// Read alternative text (`Options::marks`): pictures that have some are listed even when `enabled` is off.
    pub marks: bool,
    pub max: usize,
    /// Picture part names in first-seen order.
    pub parts: Vec<String>,
    seen: HashSet<String>,
}

impl Images {
    pub fn new(enabled: bool, max: usize) -> Images {
        Images {
            enabled,
            marks: false,
            max,
            parts: Vec::new(),
            seen: HashSet::new(),
        }
    }

    /// An image block for a picture relationship, or None (vector formats, external, over the limit, off); with alternative text: kept as read with `marks`, and with `marks` a picture
    /// that has alternative text is listed (without its part) even when pictures are off.
    pub fn block_alt(
        &mut self,
        pkg: &Package,
        rels: &Rels,
        rid: &str,
        alt: Option<&str>,
    ) -> Option<Block> {
        let alt = alt
            .map(str::trim)
            .filter(|a| self.marks && !a.is_empty())
            .map(str::to_string);
        if !self.enabled {
            return alt.map(Block::picture_alt);
        }
        match self.part_block(pkg, rels, rid) {
            Some(mut b) => {
                b.alt = alt;
                Some(b)
            }
            None => alt.map(Block::picture_alt),
        }
    }

    fn part_block(&mut self, pkg: &Package, rels: &Rels, rid: &str) -> Option<Block> {
        let rel = rels.get(rid)?;
        if rel.external {
            return None;
        }
        let ext = rel.target.rsplit('.').next().unwrap_or("").to_lowercase();
        if !matches!(
            ext.as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "bmp" | "tif" | "tiff" | "webp"
        ) || !pkg.has(&rel.target)
        {
            return None; // vector formats (emf/wmf/svg) are skipped
        }
        if !self.seen.contains(&rel.target) {
            if self.parts.len() >= self.max {
                return None;
            }
            self.seen.insert(rel.target.clone());
            self.parts.push(rel.target.clone());
        }
        Some(Block::image(rel.target.clone()))
    }
}
