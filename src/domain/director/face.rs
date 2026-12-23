//! Faces in a picture, and where they are.

/// A part of a picture, in shares of its width and height.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Area {
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    fn size(&self) -> f32 {
        self.width.max(0.0) * self.height.max(0.0)
    }

    /// What two areas have in common, as a share of what they cover.
    pub fn shared(&self, other: &Self) -> f32 {
        let wide = self.right().min(other.right()) - self.x.max(other.x);
        let high = self.bottom().min(other.bottom()) - self.y.max(other.y);
        let both = wide.max(0.0) * high.max(0.0);
        let covered = self.size() + other.size() - both;
        if covered > 0.0 {
            both / covered
        } else {
            0.0
        }
    }

    /// The smallest area with both in it.
    pub fn with(&self, other: &Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Self {
            x,
            y,
            width: self.right().max(other.right()) - x,
            height: self.bottom().max(other.bottom()) - y,
        }
    }

    /// Between this one (0) and another (1).
    pub fn towards(&self, other: &Self, share: f32) -> Self {
        let between = |a: f32, b: f32| a + (b - a) * share;
        Self {
            x: between(self.x, other.x),
            y: between(self.y, other.y),
            width: between(self.width, other.width),
            height: between(self.height, other.height),
        }
    }

    /// How much of it lies inside the picture.
    pub fn inside(&self) -> f32 {
        let wide = self.right().min(1.0) - self.x.max(0.0);
        let high = self.bottom().min(1.0) - self.y.max(0.0);
        if self.size() > 0.0 {
            (wide.max(0.0) * high.max(0.0) / self.size()).min(1.0)
        } else {
            0.0
        }
    }
}

/// A face that was found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Face {
    pub area: Area,
    /// The eye on the left of the picture, the other one, the nose, and the
    /// corners of the mouth, left first.
    pub marks: [(f32, f32); 5],
    /// How sure it is that this is a face, 0 to 1.
    pub sure: f32,
}

impl Face {
    /// How far it looks at the camera: 1 straight, 0 from the side. From
    /// where the nose is between the eyes.
    pub fn frontal(&self) -> f32 {
        let [one, other, nose, ..] = self.marks;
        let apart = (other.0 - one.0).abs();
        if apart < self.area.width * 0.05 {
            return 0.0;
        }
        let nose = (nose.0 - one.0.min(other.0)) / apart;
        (1.0 - (nose - 0.5).abs() * 2.0).clamp(0.0, 1.0)
    }
}
