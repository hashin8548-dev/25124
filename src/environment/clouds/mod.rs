mod density;
mod render;

pub(crate) use density::sample_cloud_density;
pub(super) use render::update_cloud_render_settings;
pub(crate) use render::{CloudRenderPlugin, CloudRenderSettings};
