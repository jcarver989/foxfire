use crate::{MarkdownPalette, Rgba, ThemeError, UiPalette};
use serde::{Deserialize, Deserializer};
use std::{collections::BTreeMap, sync::LazyLock};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UiPaletteDocument {
    canvas: Rgba,
    surface: Rgba,
    surface_hover: Rgba,
    surface_selected: Rgba,
    chrome: Option<Rgba>,
    elevated: Option<Rgba>,
    input: Option<Rgba>,
    sunken: Option<Rgba>,
    text: Rgba,
    text_secondary: Rgba,
    text_muted: Rgba,
    border: Rgba,
    border_subtle: Option<Rgba>,
    accent: Rgba,
    accent_hover: Option<Rgba>,
    accent_tint: Option<Rgba>,
    accent_foreground: Rgba,
    accent_ink: Option<Rgba>,
    info: Rgba,
    positive: Rgba,
    warning: Rgba,
    destructive: Rgba,
    destructive_foreground: Rgba,
    scrim: Rgba,
    glass: Option<Rgba>,
    deep: Option<Rgba>,
}

impl From<UiPaletteDocument> for UiPalette {
    fn from(document: UiPaletteDocument) -> Self {
        let chrome = document.chrome.unwrap_or(document.surface);
        let elevated = document.elevated.unwrap_or_else(|| document.surface_hover.mix(document.canvas, 128));
        let Rgba { r, g, b, .. } = document.accent;
        let deep = Rgba { a: u8::MAX, ..document.scrim };
        Self {
            chrome,
            elevated,
            sunken: document.sunken.unwrap_or(chrome),
            accent_hover: document.accent_hover.unwrap_or_else(|| document.accent.mix(document.text, 230)),
            accent_tint: document.accent_tint.unwrap_or(Rgba::new(r, g, b, 31)),
            accent_ink: document.accent_ink.unwrap_or(document.accent),
            glass: document.glass.unwrap_or(elevated),
            deep: document.deep.unwrap_or(deep),
            input: document.input.unwrap_or(document.canvas),
            border_subtle: document.border_subtle.unwrap_or_else(|| document.border.mix(document.canvas, 128)),
            canvas: document.canvas,
            surface: document.surface,
            surface_hover: document.surface_hover,
            surface_selected: document.surface_selected,
            text: document.text,
            text_secondary: document.text_secondary,
            text_muted: document.text_muted,
            border: document.border,
            accent: document.accent,
            accent_foreground: document.accent_foreground,
            info: document.info,
            positive: document.positive,
            warning: document.warning,
            destructive: document.destructive,
            destructive_foreground: document.destructive_foreground,
            scrim: document.scrim,
        }
    }
}

pub(crate) fn palette<'de, D: Deserializer<'de>>(deserializer: D) -> Result<UiPalette, D::Error> {
    UiPaletteDocument::deserialize(deserializer).map(UiPalette::from)
}

/// Every role of the palette, in the order `UiPalette` declares them.
pub(crate) fn colors(ui: UiPalette) -> Vec<Rgba> {
    let mut colors = Vec::new();
    ui.map(|color| colors.push(color));
    colors
}

pub(crate) const fn markdown_colors(markdown: &MarkdownPalette) -> [Rgba; 7] {
    [
        markdown.heading,
        markdown.link,
        markdown.quote,
        markdown.inline_code,
        markdown.inline_code_background,
        markdown.code,
        markdown.code_background,
    ]
}

pub(crate) const fn bytes(color: Rgba) -> [u8; 4] {
    [color.r, color.g, color.b, color.a]
}

static BUILTINS: LazyLock<Result<BTreeMap<String, UiPalette>, ThemeError>> = LazyLock::new(|| {
    serde_json::from_slice::<BTreeMap<String, UiPaletteDocument>>(include_bytes!("../assets/ui.json"))
        .map(|palettes| palettes.into_iter().map(|(id, palette)| (id, palette.into())).collect())
        .map_err(|error| ThemeError::Parse { message: error.to_string() })
});

pub(crate) fn builtin(id: &str) -> Result<UiPalette, ThemeError> {
    BUILTINS
        .as_ref()
        .map_err(Clone::clone)?
        .get(id)
        .copied()
        .ok_or_else(|| ThemeError::Parse { message: format!("built-in theme `{id}` has no UI palette") })
}
