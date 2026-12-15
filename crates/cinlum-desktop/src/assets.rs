use velorra::{CompositeAssets, StaticAssets};

const ICON_CINLUM: &str = include_str!("../../../assets/cinlum.svg");

const CINLUM_CUSTOM_ASSETS: &[(&str, &str)] = &[("icons/cinlum.svg", ICON_CINLUM)];

/// Cinlum brand mark layered over `velorra`'s embedded icon set.
pub fn cinlum_assets() -> CompositeAssets<StaticAssets> {
    CompositeAssets::with_kit(StaticAssets(CINLUM_CUSTOM_ASSETS))
}
