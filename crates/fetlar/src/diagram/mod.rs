#![allow(dead_code)] // wired up by the format readers in later tasks
//! Reading diagrams: shapes and connectors become a graph of steps and links. Format-free; the readers of
//! each format (PowerPoint, Word, Excel) collect plain shapes and lines and hand them to [`resolve::build`].

pub(crate) mod docx;
pub(crate) mod drawingml;
pub(crate) mod geom;
pub(crate) mod pptx;
pub(crate) mod render;
pub(crate) mod resolve;
pub(crate) mod smartart;
pub(crate) mod svg;
pub(crate) mod xlsx;
