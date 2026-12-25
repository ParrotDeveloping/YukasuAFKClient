/// Servers love symbols such as ✔ and ⛏. Windows' emoji font only has them as color glyphs,
/// which the software renderer cannot draw, so prefer the monochrome symbol font.
pub fn use_symbol_font() {
    use slint::fontique_012::{fontique::GenericFamily, shared_collection};
    let mut fonts = shared_collection();
    if let Some(symbols) = fonts.family_id("Segoe UI Symbol") {
        fonts.set_generic_families(GenericFamily::Emoji, [symbols].into_iter());
        fonts.append_generic_families(GenericFamily::SystemUi, [symbols].into_iter());
    }
}
