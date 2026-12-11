use std::sync::LazyLock;
use syntect::highlighting::{Color, StyleModifier, Theme, ThemeItem};

fn color(hex: u32) -> Color {
    let [_, r, g, b] = hex.to_be_bytes();
    Color { r, g, b, a: 255 }
}

// Keep syntax contrast independent of the tinted diff backgrounds.
pub static THEMES: LazyLock<[Theme; 2]> = LazyLock::new(|| {
    std::array::from_fn(|mode| {
        let mut theme = Theme::default();
        theme.settings.foreground = Some(color([0x383e49, 0xd4d8df][mode]));
        for (scopes, light, dark) in [
            (
                "comment, punctuation.definition.comment",
                0x66727d,
                0x979eaa,
            ),
            ("keyword, storage", 0x9648a4, 0xc792da),
            (
                "entity.name.function, support.function, variable.function",
                0x326bb5,
                0x82b9ef,
            ),
            (
                "entity.name.type, entity.name.class, support.type, storage.type.numeric",
                0x95651e,
                0xe7bd7d,
            ),
            ("string, constant.other.symbol", 0x497331, 0xa2c989),
            (
                "constant.numeric, constant.language, constant.character",
                0xa45b27,
                0xe4a36f,
            ),
            ("keyword.operator, support.constant", 0x276d78, 0x79c4ca),
        ] {
            theme.scopes.push(ThemeItem {
                scope: scopes.parse().expect("valid TextMate scope selector"),
                style: StyleModifier {
                    foreground: Some(color([light, dark][mode])),
                    ..Default::default()
                },
            });
        }
        theme
    })
});
