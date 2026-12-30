//! `data/buttons.json` was written by the official Python SDK 0.10.0. The same buttons built here
//! must give the same JSON.
use karbo::*;
use serde_json::{json, Value};

#[test]
fn same_json_as_the_python_sdk() {
    let all = Button::new("all", "All")
        .style(
            ButtonStyle::default()
                .color("#112233")
                .text_color("#445566")
                .gradient(Gradient::new("#22C55E", "#15803D").direction("diagonal"))
                .shape("capsule")
                .corner_radius(20),
        )
        .interaction(SwipeInteraction::new("Slide").fill_color("#010203"))
        .animation(Pulse::new(900))
        .animation(Neon::new("#ABCDEF", 7))
        .animation(Glitch::new(4, 1500))
        .animation(Outline::new("#FEDCBA", 3, 9))
        .particles(Particles::new("star").color("#123456").intensity(5));
    let defaults = Button::new("defaults", "Defaults")
        .style(ButtonStyle::default().gradient(Gradient::new("#1", "#2")))
        .interaction(SwipeInteraction::new("x"))
        .animation(Pulse::default())
        .animation(Neon::default())
        .animation(Glitch::default())
        .animation(Outline::default())
        .particles(Particles::new("star"));
    let presets = [
        ("spark", SparkParticles()),
        ("confetti", ConfettiParticles()),
        ("heart", HeartParticles()),
        ("pixel", PixelParticles()),
        ("smoke", SmokeParticles()),
    ];
    let presets: Vec<_> = presets
        .into_iter()
        .map(|(n, p)| Button::new(n, n).particles(p))
        .collect();
    let raw = ButtonItem::try_from(json!({"id": "raw", "new_field": 1})).unwrap();
    let rows = ButtonRows::new()
        .single(Button::new("plain", "Plain"))
        .row([all, defaults])
        .row(Vec::<Button>::new())
        .row(presets)
        .row([raw, Button::new("mixed", "Mixed").into()]);
    let python: Value = serde_json::from_str(include_str!("data/buttons.json")).unwrap();
    assert_eq!(buttons_to_dict(&rows).unwrap(), python);
}
