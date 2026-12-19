use crate::theme::VeloxPalette;
use iced::mouse;
use iced::widget::canvas::{self, Frame, Geometry, Path, Stroke};
use iced::{Color, Point, Rectangle, Renderer, Size, Theme};

pub struct ThroughputChart {
    pub samples: Vec<f64>,
    pub palette: VeloxPalette,
    pub accent: Color,
}

impl<Message> canvas::Program<Message> for ThroughputChart {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let w = bounds.width;
        let h = bounds.height;
        let pad_top = 8.0;
        let pad_bottom = 6.0;
        let usable_h = (h - pad_top - pad_bottom).max(1.0);

        // Background plate
        frame.fill_rectangle(
            Point::ORIGIN,
            Size::new(w, h),
            self.palette.surface_alt,
        );

        // Subtle horizontal reference grid lines
        let grid_stroke = Stroke::default()
            .with_width(1.0)
            .with_color(Color::from_rgba(
                self.palette.border_strong.r,
                self.palette.border_strong.g,
                self.palette.border_strong.b,
                0.40,
            ));
        for frac in [0.25_f32, 0.5, 0.75] {
            let y = pad_top + usable_h * frac;
            let line = Path::line(Point::new(0.0, y), Point::new(w, y));
            frame.stroke(&line, grid_stroke);
        }

        if self.samples.len() < 2 {
            // Flat baseline indicator
            let base_y = h - pad_bottom;
            let base = Path::line(Point::new(0.0, base_y), Point::new(w, base_y));
            frame.stroke(
                &base,
                Stroke::default()
                    .with_width(1.5)
                    .with_color(Color::from_rgba(
                        self.accent.r,
                        self.accent.g,
                        self.accent.b,
                        0.35,
                    )),
            );
            return vec![frame.into_geometry()];
        }

        let max_val = self
            .samples
            .iter()
            .copied()
            .fold(1.0_f64, f64::max);
        let count = self.samples.len();
        let step_x = w / (count - 1) as f32;

        let points: Vec<Point> = self
            .samples
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let x = i as f32 * step_x;
                let norm = (*v / max_val).clamp(0.0, 1.0) as f32;
                let y = pad_top + usable_h * (1.0 - norm);
                Point::new(x, y)
            })
            .collect();

        // Filled translucent area under curve
        let fill_path = Path::new(|builder| {
            builder.move_to(Point::new(points[0].x, h));
            for pt in &points {
                builder.line_to(*pt);
            }
            builder.line_to(Point::new(points[points.len() - 1].x, h));
            builder.close();
        });
        frame.fill(
            &fill_path,
            Color::from_rgba(self.accent.r, self.accent.g, self.accent.b, 0.16),
        );

        // Crisp curve stroke
        let line_path = Path::new(|builder| {
            builder.move_to(points[0]);
            for pt in &points[1..] {
                builder.line_to(*pt);
            }
        });
        frame.stroke(
            &line_path,
            Stroke::default().with_width(2.0).with_color(self.accent),
        );

        // Latest sample glowing dot
        if let Some(last) = points.last() {
            frame.fill(
                &Path::circle(*last, 5.5),
                Color::from_rgba(self.accent.r, self.accent.g, self.accent.b, 0.28),
            );
            frame.fill(&Path::circle(*last, 2.8), self.accent);
        }

        vec![frame.into_geometry()]
    }
}
