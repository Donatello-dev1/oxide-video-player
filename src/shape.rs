//! How the picture sits in the window: its shape, whether it fills the screen, and how far it is enlarged.
use crate::app::{fit, Area};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Shape {
    /// Another width and height than the file says.
    pub aspect: Option<(u8, u8)>,
    /// Cut off what does not fit, so that there are no black bars.
    pub fill: bool,
    /// Pull the picture to the shape of the screen.
    pub stretch: bool,
    pub zoom: f32,
}

impl Default for Shape {
    fn default() -> Self {
        Self { aspect: None, fill: false, stretch: false, zoom: 1.0 }
    }
}

pub const ASPECTS: [Option<(u8, u8)>; 5] = [None, Some((16, 9)), Some((4, 3)), Some((21, 9)), Some((1, 1))];
pub const ZOOMS: [f32; 6] = [1.0, 1.1, 1.2, 1.33, 1.5, 2.0];

impl Shape {
    pub fn aspect_name(a: Option<(u8, u8)>) -> String {
        a.map_or("As the film is".into(), |(w, h)| format!("{w}:{h}"))
    }

    /// The whole choice in a word or two.
    pub fn name(&self) -> String {
        let mut v = vec![];
        if self.stretch {
            v.push("stretched".to_string());
        } else {
            v.extend(self.aspect.map(|(w, h)| format!("{w}:{h}")));
            if self.fill {
                v.push("fills the screen".into());
            }
        }
        if self.zoom > 1.001 {
            v.push(format!("{:.0}%", self.zoom * 100.0));
        }
        if v.is_empty() { "whole picture".into() } else { v.join(", ") }
    }

    /// Where a film of this shape goes. May reach beyond `area` on purpose.
    pub fn place(&self, area: Area, film: f32) -> Area {
        let a = self.aspect.map_or(film, |(w, h)| w as f32 / h as f32).clamp(0.1, 10.0);
        let r = if self.stretch {
            area
        } else if self.fill {
            let w = area.2.max(area.3 * a);
            let h = w / a;
            (area.0 + (area.2 - w) / 2.0, area.1 + (area.3 - h) / 2.0, w, h)
        } else {
            fit(area, a)
        };
        let z = self.zoom.clamp(1.0, 4.0);
        let (w, h) = ((r.2 * z).round().max(16.0), (r.3 * z).round().max(16.0));
        ((r.0 + (r.2 - w) / 2.0).round(), (r.1 + (r.3 - h) / 2.0).round(), w, h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_cartoons_on_a_wide_screen() {
        let screen = (0.0, 0.0, 2560.0, 1440.0);
        let film = 4.0 / 3.0;
        let s = Shape::default();
        assert_eq!(s.place(screen, film), (320.0, 0.0, 1920.0, 1440.0));
        let fill = Shape { fill: true, ..s };
        assert_eq!(fill.place(screen, film), (0.0, -240.0, 2560.0, 1920.0), "no bars, cut above and below");
        assert_eq!(Shape { stretch: true, ..s }.place(screen, film), screen);
        assert_eq!(Shape { aspect: Some((16, 9)), ..s }.place(screen, film), screen);
        let z = Shape { zoom: 1.5, ..s }.place(screen, film);
        assert_eq!((z.2, z.3, z.0 + z.2 / 2.0), (2880.0, 2160.0, 1280.0));
        assert_eq!(fill.place(screen, 16.0 / 9.0), screen, "nothing to cut");
        assert_eq!((s.name(), fill.name()), ("whole picture".into(), "fills the screen".into()));
    }
}
