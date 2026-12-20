//! Pure visualisation geometry: scales, series preparation and layouts.
//!
//! The renderers (Canvas 2D / WebGL) read these answers; host tests decide them.
//! Rules encoded here:
//! * a gap breaks a line — never interpolate across it and never zero-fill;
//! * an unobserved value is `None`, never 0;
//! * time axes are computed from the data window, not from "now";
//! * a layout never invents nodes or edges that are not in the input.
pub mod layout;
pub mod scale;
pub mod series;

#[allow(unused_imports)]
pub use layout::*;
#[allow(unused_imports)]
pub use scale::*;
#[allow(unused_imports)]
pub use series::*;
