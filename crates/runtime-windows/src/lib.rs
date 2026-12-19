//! BetterDiscord's runtime for Windows: the DLL loaded into Discord Phoenix.
//!
//! This build is a probe. It resolves function anchors in the host image and
//! logs the structured buffers Phoenix uploads to D3D11 (where quads end up).
//! The D3D11 hooks pass every call through unchanged.

pub mod anchors;
#[cfg(all(windows, target_arch = "x86_64", feature = "phoenix-layout"))]
mod phoenix_layout;

/// String literals that each identify one GPUI/DirectX function in Phoenix.
pub const ANCHORS: &[&str] = &[
	"Creating DirectX renderer",
	"Creating DirectX render pipelines",
	"Setting swap chain for DirectComposition",
];

#[cfg(windows)]
mod background;
#[cfg(windows)]
mod panels;
#[cfg(windows)]
mod layout;
#[cfg(any(windows, test))]
mod damage;
#[cfg(windows)]
mod hover;
#[cfg(windows)]
mod d3d;
#[cfg(windows)]
mod hook;
#[cfg(windows)]
mod cursor;
#[cfg(windows)]
mod style;
#[cfg(all(windows, feature = "native-gpui"))]
mod native;
#[cfg(all(windows, feature = "native-gpui"))]
pub use native::themed_element;
#[cfg(all(windows, feature = "native-gpui"))]
pub use style::{apply_native_layout, refine_native_layout, refresh as refresh_themes};
#[cfg(windows)]
mod entry;
