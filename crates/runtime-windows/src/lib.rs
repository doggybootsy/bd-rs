//! BetterDiscord's runtime for Windows: the DLL loaded into Discord Phoenix.
//!
//! This build is a probe. It resolves function anchors in the host image and
//! logs the structured buffers Phoenix uploads to D3D11 (where quads end up).
//! The D3D11 hooks pass every call through unchanged.

pub mod anchors;

/// String literals that each identify one GPUI/DirectX function in Phoenix.
pub const ANCHORS: &[&str] = &[
	"Creating DirectX renderer",
	"Creating DirectX render pipelines",
	"Setting swap chain for DirectComposition",
];

#[cfg(windows)]
mod background;
#[cfg(windows)]
mod d3d;
#[cfg(windows)]
mod hook;
#[cfg(windows)]
mod cursor;
#[cfg(windows)]
mod style;
#[cfg(windows)]
mod entry;
