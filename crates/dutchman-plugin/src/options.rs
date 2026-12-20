use serde::{Deserialize, Serialize};

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpAxis {
    /// Stand the design up when its source states it is Y-up; otherwise keep its axes.
    #[default]
    Auto,
    /// Keep the file's axes.
    AsIs,
    /// Always rotate +Y to +Z.
    StandUp,
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    /// Explicit host language tag; never persisted with conversion preferences.
    pub locale: Option<String>,
    pub editable_history: bool,
    pub up_axis: UpAxis,
    pub include_hidden_bodies: bool,
    /// The folder the person picked for part files, which SolidCraft grants for this import
    /// only. The plugin reads it through the grant named `parts_folder`, never by this path.
    pub parts_folder: Option<String>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            locale: None,
            editable_history: true,
            up_axis: UpAxis::Auto,
            include_hidden_bodies: false,
            parts_folder: None,
        }
    }
}
