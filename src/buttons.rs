//! Inline buttons. Typed rows are serialized directly into the request.
//! Server-specific additions may be mixed in as raw JSON objects.
//!
//! ```
//! use karbo::{Button, ButtonRows, ButtonStyle, Gradient, Particles, Pulse, SwipeInteraction};
//! let style = ButtonStyle::default().shape("capsule")
//!     .gradient(Gradient::new("#22C55E", "#15803D").direction("diagonal"));
//! let rows = ButtonRows::new()
//!     .row([Button::new("ok", "Confirm").style(style).animation(Pulse::new(900))
//!               .interaction(SwipeInteraction::new("Slide to confirm"))
//!               .particles(Particles::spark()),
//!           Button::new("no", "Cancel")])
//!     .single(Button::new("back", "Back"));
//! assert_eq!(rows.len(), 2);
//! ```
use serde::{Serialize, Serializer};
use serde_json::{Map, Value};
use std::borrow::Cow;

// Static theme values can be shared across all buttons without heap allocations.
type Text = Cow<'static, str>;
const BLUE: &str = "#6C8CFF";
const WHITE: &str = "#FFFFFF";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Gradient {
    #[serde(rename = "start_hex")]
    pub start: Text,
    #[serde(rename = "end_hex")]
    pub end: Text,
    pub direction: Text,
}

impl Gradient {
    pub fn new(start: impl Into<Text>, end: impl Into<Text>) -> Self {
        Self {
            start: start.into(),
            end: end.into(),
            direction: "horizontal".into(),
        }
    }

    pub fn direction(mut self, direction: impl Into<Text>) -> Self {
        self.direction = direction.into();
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ButtonStyle {
    pub color: Text,
    pub text_color: Text,
    pub gradient: Option<Gradient>,
    pub shape: Text,
    pub corner_radius: i32,
}

impl Default for ButtonStyle {
    fn default() -> Self {
        Self {
            color: BLUE.into(),
            text_color: WHITE.into(),
            gradient: None,
            shape: "rectangle".into(),
            corner_radius: 12,
        }
    }
}

impl ButtonStyle {
    pub fn color(mut self, color: impl Into<Text>) -> Self {
        self.color = color.into();
        self
    }
    pub fn text_color(mut self, color: impl Into<Text>) -> Self {
        self.text_color = color.into();
        self
    }
    pub fn shape(mut self, shape: impl Into<Text>) -> Self {
        self.shape = shape.into();
        self
    }
    pub fn corner_radius(mut self, radius: i32) -> Self {
        self.corner_radius = radius;
        self
    }
    pub fn gradient(mut self, gradient: Gradient) -> Self {
        self.gradient = Some(gradient);
        self
    }
}

impl Serialize for ButtonStyle {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Color<'a> {
            hex: &'a str,
            text_hex: &'a str,
            gradient: Option<&'a Gradient>,
        }
        #[derive(Serialize)]
        struct Style<'a> {
            shape: &'a str,
            corner_radius: i32,
            color: Color<'a>,
        }
        Style {
            shape: &self.shape,
            corner_radius: self.corner_radius,
            color: Color {
                hex: &self.color,
                text_hex: &self.text_color,
                gradient: self.gradient.as_ref(),
            },
        }
        .serialize(serializer)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TapInteraction;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwipeInteraction {
    pub text: String,
    pub fill_color: Text,
}

impl SwipeInteraction {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            fill_color: "#22C55E".into(),
        }
    }
    pub fn fill_color(mut self, color: impl Into<Text>) -> Self {
        self.fill_color = color.into();
        self
    }
}

impl Serialize for TapInteraction {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry("type", "tap")?;
        map.end()
    }
}

impl Serialize for SwipeInteraction {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        #[derive(Serialize)]
        struct Swipe<'a> {
            text: &'a str,
            fill_hex: &'a str,
        }
        let mut map = serializer.serialize_map(Some(2))?;
        map.serialize_entry("type", "swipe")?;
        map.serialize_entry(
            "swipe",
            &Swipe {
                text: &self.text,
                fill_hex: &self.fill_color,
            },
        )?;
        map.end()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Interaction {
    Tap(TapInteraction),
    Swipe(SwipeInteraction),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename = "pulse")]
pub struct Pulse {
    pub speed_ms: i32,
}
impl Pulse {
    pub fn new(speed_ms: i32) -> Self {
        Self { speed_ms }
    }
}
impl Default for Pulse {
    fn default() -> Self {
        Self::new(1200)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename = "neon")]
pub struct Neon {
    #[serde(rename = "color_hex")]
    pub color: Text,
    pub blur: i32,
}
impl Neon {
    pub fn new(color: impl Into<Text>, blur: i32) -> Self {
        Self {
            color: color.into(),
            blur,
        }
    }
}
impl Default for Neon {
    fn default() -> Self {
        Self::new(BLUE, 12)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename = "glitch")]
pub struct Glitch {
    pub intensity_px: i32,
    pub frequency_ms: i32,
}
impl Glitch {
    pub fn new(intensity_px: i32, frequency_ms: i32) -> Self {
        Self {
            intensity_px,
            frequency_ms,
        }
    }
}
impl Default for Glitch {
    fn default() -> Self {
        Self::new(3, 2500)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename = "outline")]
pub struct Outline {
    #[serde(rename = "color_hex")]
    pub color: Text,
    pub thickness_px: i32,
    pub corner_radius: i32,
}
impl Outline {
    pub fn new(color: impl Into<Text>, thickness_px: i32, corner_radius: i32) -> Self {
        Self {
            color: color.into(),
            thickness_px,
            corner_radius,
        }
    }
}
impl Default for Outline {
    fn default() -> Self {
        Self::new(WHITE, 2, 12)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Animation {
    Pulse(Pulse),
    Neon(Neon),
    Glitch(Glitch),
    Outline(Outline),
}

macro_rules! convert {
    ($variant:ident, $ty:ident => $container:ident) => {
        impl From<$ty> for $container {
            fn from(value: $ty) -> Self {
                Self::$variant(value)
            }
        }
    };
}
convert!(Tap,TapInteraction=>Interaction);
convert!(Swipe,SwipeInteraction=>Interaction);
convert!(Pulse,Pulse=>Animation);
convert!(Neon,Neon=>Animation);
convert!(Glitch,Glitch=>Animation);
convert!(Outline,Outline=>Animation);

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Particles {
    #[serde(rename = "type")]
    pub kind: Text,
    #[serde(rename = "color_hex")]
    pub color: Text,
    pub intensity: i32,
}

impl Particles {
    pub fn new(kind: impl Into<Text>) -> Self {
        Self {
            kind: kind.into(),
            color: "#FFD54F".into(),
            intensity: 3,
        }
    }
    pub fn color(mut self, color: impl Into<Text>) -> Self {
        self.color = color.into();
        self
    }
    pub fn intensity(mut self, intensity: i32) -> Self {
        self.intensity = intensity;
        self
    }
}

macro_rules! preset {
    ($name:ident, $alias:ident, $color:literal) => {
        impl Particles {
            pub fn $name() -> Self {
                Self::new(stringify!($name)).color($color)
            }
        }
        #[allow(non_snake_case)]
        #[doc=concat!("Python SDK preset. Equivalent to `Particles::",stringify!($name),"()`.")]
        pub fn $alias() -> Particles {
            Particles::$name()
        }
    };
}
preset!(spark, SparkParticles, "#FFD54F");
preset!(confetti, ConfettiParticles, "#FF7AB6");
preset!(heart, HeartParticles, "#FF4D6D");
preset!(pixel, PixelParticles, "#22C55E");
preset!(smoke, SmokeParticles, "#9CA3AF");

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Button {
    pub id: String,
    pub label: String,
    #[serde(flatten)]
    pub style: ButtonStyle,
    pub interaction: Interaction,
    pub animations: Vec<Animation>,
    pub particles: Option<Particles>,
}

impl Button {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            style: ButtonStyle::default(),
            interaction: TapInteraction.into(),
            animations: Vec::new(),
            particles: None,
        }
    }
    pub fn style(mut self, style: ButtonStyle) -> Self {
        self.style = style;
        self
    }
    pub fn interaction(mut self, action: impl Into<Interaction>) -> Self {
        self.interaction = action.into();
        self
    }
    pub fn animation(mut self, a: impl Into<Animation>) -> Self {
        self.animations.push(a.into());
        self
    }
    pub fn animations(mut self, items: impl IntoIterator<Item = Animation>) -> Self {
        self.animations.extend(items);
        self
    }
    pub fn particles(mut self, particles: Particles) -> Self {
        self.particles = Some(particles);
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ButtonError {
    #[error("expected an array of button rows")]
    Rows,
    #[error("button row {0} must be an array")]
    Row(usize),
    #[error("button at row {row}, column {column} must be an object")]
    Item { row: usize, column: usize },
}

/// For mixed rows, including pass-through fields unknown to this SDK.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ButtonItem {
    Typed(Box<Button>),
    Raw(Map<String, Value>),
}
impl From<Button> for ButtonItem {
    fn from(button: Button) -> Self {
        Self::Typed(Box::new(button))
    }
}
impl From<Map<String, Value>> for ButtonItem {
    fn from(map: Map<String, Value>) -> Self {
        Self::Raw(map)
    }
}
impl TryFrom<Value> for ButtonItem {
    type Error = ButtonError;
    fn try_from(v: Value) -> Result<Self, Self::Error> {
        if let Value::Object(map) = v {
            Ok(Self::Raw(map))
        } else {
            Err(ButtonError::Item { row: 0, column: 0 })
        }
    }
}

/// Typed rows keep the caller's button vector without boxing or cloning buttons.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ButtonRow {
    Typed(Vec<Button>),
    Mixed(Vec<ButtonItem>),
}
impl From<Button> for ButtonRow {
    fn from(button: Button) -> Self {
        Self::Typed(vec![button])
    }
}
impl From<Vec<Button>> for ButtonRow {
    fn from(v: Vec<Button>) -> Self {
        Self::Typed(v)
    }
}
impl From<Vec<ButtonItem>> for ButtonRow {
    fn from(v: Vec<ButtonItem>) -> Self {
        Self::Mixed(v)
    }
}
impl<const N: usize> From<[Button; N]> for ButtonRow {
    fn from(v: [Button; N]) -> Self {
        Self::Typed(v.into())
    }
}
impl<const N: usize> From<[ButtonItem; N]> for ButtonRow {
    fn from(v: [ButtonItem; N]) -> Self {
        Self::Mixed(v.into())
    }
}

/// A list of rows. A single button becomes a one-button row. Empty rows are skipped.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ButtonRows(Vec<ButtonRow>);

impl ButtonRows {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn as_slice(&self) -> &[ButtonRow] {
        &self.0
    }
    pub fn push(&mut self, row: impl Into<ButtonRow>) {
        match row.into() {
            ButtonRow::Typed(items) if items.is_empty() => (),
            ButtonRow::Mixed(items) if items.is_empty() => (),
            row => self.0.push(row),
        }
    }
    pub fn row(mut self, row: impl Into<ButtonRow>) -> Self {
        self.push(row);
        self
    }
    pub fn single(self, button: Button) -> Self {
        self.row(button)
    }
}
impl From<Button> for ButtonRows {
    fn from(button: Button) -> Self {
        Self::new().single(button)
    }
}
impl<T: Into<ButtonRow>> FromIterator<T> for ButtonRows {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let it = iter.into_iter();
        let mut rows = Self(Vec::with_capacity(it.size_hint().0));
        for row in it {
            rows.push(row);
        }
        rows
    }
}
impl<T: Into<ButtonRow>> From<Vec<T>> for ButtonRows {
    fn from(v: Vec<T>) -> Self {
        v.into_iter().collect()
    }
}
impl<T: Into<ButtonRow>, const N: usize> From<[T; N]> for ButtonRows {
    fn from(v: [T; N]) -> Self {
        v.into_iter().collect()
    }
}
impl TryFrom<Value> for ButtonRows {
    type Error = ButtonError;
    fn try_from(rows: Value) -> Result<Self, Self::Error> {
        let Value::Array(rows) = rows else {
            return Err(ButtonError::Rows);
        };
        let mut out = Self::new();
        for (row, data) in rows.into_iter().enumerate() {
            let Value::Array(items) = data else {
                return Err(ButtonError::Row(row));
            };
            let items = items
                .into_iter()
                .enumerate()
                .map(|(column, v)| {
                    ButtonItem::try_from(v).map_err(|_| ButtonError::Item { row, column })
                })
                .collect::<Result<Vec<_>, _>>()?;
            out.push(items);
        }
        Ok(out)
    }
}

/// Explicitly materialize JSON for inspection. Sending can serialize `ButtonRows` directly.
pub fn buttons_to_dict(rows: &ButtonRows) -> serde_json::Result<Value> {
    serde_json::to_value(rows)
}
