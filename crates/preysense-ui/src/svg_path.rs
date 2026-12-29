//! Spec-compliant SVG path data parser shared by `build.rs` and unit tests.
//!
//! Converts all SVG path commands (`M/m`, `L/l`, `H/h`, `V/v`, `C/c`, `S/s`,
//! `Q/q`, `T/t`, `A/a`, `Z/z`) plus WPF `F0`/`F1` fill-rule prefixes into
//! flat cubic/line primitives (`MoveTo`, `LineTo`, `CubicTo`, `Close`) with zero
//! runtime XML parsing.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillRule {
    EvenOdd,
    NonZero,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PathCommand {
    MoveTo(f32, f32),
    LineTo(f32, f32),
    CubicTo {
        c1x: f32,
        c1y: f32,
        c2x: f32,
        c2y: f32,
        x: f32,
        y: f32,
    },
    Close,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedPath {
    pub fill_rule: FillRule,
    pub commands: Vec<PathCommand>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathParseError {
    pub offset: usize,
    pub message: String,
}

impl core::fmt::Display for PathParseError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "SVG path error at byte {}: {}",
            self.offset, self.message
        )
    }
}

/// Parses an SVG / WPF path geometry string into flat drawing commands.
pub fn parse_svg_path(input: &str) -> Result<ParsedPath, PathParseError> {
    let mut parser = Parser::new(input);
    let mut fill_rule = FillRule::EvenOdd;
    let mut commands = Vec::new();

    parser.skip_ws_and_commas();
    // Handle optional WPF Geometry fill-rule prefix (`F0` or `F1`).
    if let Some(prefix) = parser.peek_wpf_fill_rule() {
        fill_rule = prefix;
        parser.pos += 2;
        parser.skip_ws_and_commas();
    }

    let mut cur = (0.0_f64, 0.0_f64);
    let mut start = (0.0_f64, 0.0_f64);
    let mut last_cubic_ctrl: Option<(f64, f64)> = None;
    let mut last_quad_ctrl: Option<(f64, f64)> = None;
    let mut active_cmd: Option<u8> = None;

    while {
        parser.skip_ws_and_commas();
        !parser.is_eof()
    } {
        let cmd = match parser.peek_byte() {
            Some(b) if b.is_ascii_alphabetic() => {
                parser.pos += 1;
                active_cmd = Some(b);
                b
            }
            Some(_) => match active_cmd {
                Some(b'M') => b'L',
                Some(b'm') => b'l',
                Some(prev) => prev,
                None => {
                    return Err(parser.err("expected path command letter"));
                }
            },
            None => break,
        };

        match cmd {
            b'M' | b'm' => {
                let rel = cmd == b'm';
                let x = parser.read_number()?;
                let y = parser.read_number()?;
                let pt = if rel { (cur.0 + x, cur.1 + y) } else { (x, y) };
                cur = pt;
                start = pt;
                commands.push(PathCommand::MoveTo(pt.0 as f32, pt.1 as f32));
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
                active_cmd = Some(if rel { b'l' } else { b'L' });
            }
            b'L' | b'l' => {
                let rel = cmd == b'l';
                let x = parser.read_number()?;
                let y = parser.read_number()?;
                let pt = if rel { (cur.0 + x, cur.1 + y) } else { (x, y) };
                cur = pt;
                commands.push(PathCommand::LineTo(pt.0 as f32, pt.1 as f32));
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            b'H' | b'h' => {
                let rel = cmd == b'h';
                let x = parser.read_number()?;
                let nx = if rel { cur.0 + x } else { x };
                cur = (nx, cur.1);
                commands.push(PathCommand::LineTo(cur.0 as f32, cur.1 as f32));
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            b'V' | b'v' => {
                let rel = cmd == b'v';
                let y = parser.read_number()?;
                let ny = if rel { cur.1 + y } else { y };
                cur = (cur.0, ny);
                commands.push(PathCommand::LineTo(cur.0 as f32, cur.1 as f32));
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            b'C' | b'c' => {
                let rel = cmd == b'c';
                let x1 = parser.read_number()?;
                let y1 = parser.read_number()?;
                let x2 = parser.read_number()?;
                let y2 = parser.read_number()?;
                let x = parser.read_number()?;
                let y = parser.read_number()?;
                let (c1, c2, end) = if rel {
                    (
                        (cur.0 + x1, cur.1 + y1),
                        (cur.0 + x2, cur.1 + y2),
                        (cur.0 + x, cur.1 + y),
                    )
                } else {
                    ((x1, y1), (x2, y2), (x, y))
                };
                commands.push(PathCommand::CubicTo {
                    c1x: c1.0 as f32,
                    c1y: c1.1 as f32,
                    c2x: c2.0 as f32,
                    c2y: c2.1 as f32,
                    x: end.0 as f32,
                    y: end.1 as f32,
                });
                last_cubic_ctrl = Some(c2);
                last_quad_ctrl = None;
                cur = end;
            }
            b'S' | b's' => {
                let rel = cmd == b's';
                let x2 = parser.read_number()?;
                let y2 = parser.read_number()?;
                let x = parser.read_number()?;
                let y = parser.read_number()?;
                let c1 = match last_cubic_ctrl {
                    Some((lx, ly)) => (2.0 * cur.0 - lx, 2.0 * cur.1 - ly),
                    None => cur,
                };
                let (c2, end) = if rel {
                    ((cur.0 + x2, cur.1 + y2), (cur.0 + x, cur.1 + y))
                } else {
                    ((x2, y2), (x, y))
                };
                commands.push(PathCommand::CubicTo {
                    c1x: c1.0 as f32,
                    c1y: c1.1 as f32,
                    c2x: c2.0 as f32,
                    c2y: c2.1 as f32,
                    x: end.0 as f32,
                    y: end.1 as f32,
                });
                last_cubic_ctrl = Some(c2);
                last_quad_ctrl = None;
                cur = end;
            }
            b'Q' | b'q' => {
                let rel = cmd == b'q';
                let x1 = parser.read_number()?;
                let y1 = parser.read_number()?;
                let x = parser.read_number()?;
                let y = parser.read_number()?;
                let (qc, end) = if rel {
                    ((cur.0 + x1, cur.1 + y1), (cur.0 + x, cur.1 + y))
                } else {
                    ((x1, y1), (x, y))
                };
                emit_quad_as_cubic(cur, qc, end, &mut commands);
                last_quad_ctrl = Some(qc);
                last_cubic_ctrl = None;
                cur = end;
            }
            b'T' | b't' => {
                let rel = cmd == b't';
                let x = parser.read_number()?;
                let y = parser.read_number()?;
                let qc = match last_quad_ctrl {
                    Some((lx, ly)) => (2.0 * cur.0 - lx, 2.0 * cur.1 - ly),
                    None => cur,
                };
                let end = if rel { (cur.0 + x, cur.1 + y) } else { (x, y) };
                emit_quad_as_cubic(cur, qc, end, &mut commands);
                last_quad_ctrl = Some(qc);
                last_cubic_ctrl = None;
                cur = end;
            }
            b'A' | b'a' => {
                let rel = cmd == b'a';
                let rx = parser.read_number()?;
                let ry = parser.read_number()?;
                let rot_deg = parser.read_number()?;
                let large_arc = parser.read_flag()?;
                let sweep = parser.read_flag()?;
                let x = parser.read_number()?;
                let y = parser.read_number()?;
                let end = if rel { (cur.0 + x, cur.1 + y) } else { (x, y) };
                emit_arc_as_cubics(cur, rx, ry, rot_deg, large_arc, sweep, end, &mut commands);
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
                cur = end;
            }
            b'Z' | b'z' => {
                commands.push(PathCommand::Close);
                cur = start;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
                active_cmd = None;
            }
            other => {
                return Err(parser.err(&format!("unsupported command '{}'", other as char)));
            }
        }
    }

    Ok(ParsedPath {
        fill_rule,
        commands,
    })
}

fn emit_quad_as_cubic(p0: (f64, f64), q: (f64, f64), p2: (f64, f64), out: &mut Vec<PathCommand>) {
    let c1x = p0.0 + (2.0 / 3.0) * (q.0 - p0.0);
    let c1y = p0.1 + (2.0 / 3.0) * (q.1 - p0.1);
    let c2x = p2.0 + (2.0 / 3.0) * (q.0 - p2.0);
    let c2y = p2.1 + (2.0 / 3.0) * (q.1 - p2.1);
    out.push(PathCommand::CubicTo {
        c1x: c1x as f32,
        c1y: c1y as f32,
        c2x: c2x as f32,
        c2y: c2y as f32,
        x: p2.0 as f32,
        y: p2.1 as f32,
    });
}

#[allow(clippy::too_many_arguments)]
fn emit_arc_as_cubics(
    p1: (f64, f64),
    rx_in: f64,
    ry_in: f64,
    x_axis_rotation_deg: f64,
    large_arc: bool,
    sweep: bool,
    p2: (f64, f64),
    out: &mut Vec<PathCommand>,
) {
    if (p1.0 - p2.0).abs() < 1e-9 && (p1.1 - p2.1).abs() < 1e-9 {
        return;
    }
    let mut rx = rx_in.abs();
    let mut ry = ry_in.abs();
    if rx < 1e-9 || ry < 1e-9 {
        out.push(PathCommand::LineTo(p2.0 as f32, p2.1 as f32));
        return;
    }

    let phi = x_axis_rotation_deg.to_radians();
    let (sin_p, cos_p) = phi.sin_cos();

    let dx2 = (p1.0 - p2.0) * 0.5;
    let dy2 = (p1.1 - p2.1) * 0.5;
    let x1p = cos_p * dx2 + sin_p * dy2;
    let y1p = -sin_p * dx2 + cos_p * dy2;

    let rx_sq = rx * rx;
    let ry_sq = ry * ry;
    let x1p_sq = x1p * x1p;
    let y1p_sq = y1p * y1p;

    let lambda = x1p_sq / rx_sq + y1p_sq / ry_sq;
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
    }

    let rx_sq = rx * rx;
    let ry_sq = ry * ry;
    let num = (rx_sq * ry_sq - rx_sq * y1p_sq - ry_sq * x1p_sq).max(0.0);
    let den = rx_sq * y1p_sq + ry_sq * x1p_sq;
    let sign = if large_arc == sweep { -1.0 } else { 1.0 };
    let coef = if den > 1e-12 {
        sign * (num / den).sqrt()
    } else {
        0.0
    };

    let cxp = coef * (rx * y1p / ry);
    let cyp = coef * -(ry * x1p / rx);
    let cx = cos_p * cxp - sin_p * cyp + (p1.0 + p2.0) * 0.5;
    let cy = sin_p * cxp + cos_p * cyp + (p1.1 + p2.1) * 0.5;

    let ux = (x1p - cxp) / rx;
    let uy = (y1p - cyp) / ry;
    let vx = (-x1p - cxp) / rx;
    let vy = (-y1p - cyp) / ry;

    let theta1 = vec_angle(1.0, 0.0, ux, uy);
    let mut dtheta = vec_angle(ux, uy, vx, vy);
    if !sweep && dtheta > 0.0 {
        dtheta -= core::f64::consts::TAU;
    } else if sweep && dtheta < 0.0 {
        dtheta += core::f64::consts::TAU;
    }

    let segs = (dtheta.abs() / (core::f64::consts::FRAC_PI_2))
        .ceil()
        .max(1.0) as usize;
    let delta = dtheta / segs as f64;
    let half_tan = (delta * 0.5).tan();
    let alpha = delta.sin() * (((4.0 + 3.0 * half_tan * half_tan).sqrt() - 1.0) / 3.0);

    let map = |ux: f64, uy: f64| -> (f64, f64) {
        (
            cos_p * rx * ux - sin_p * ry * uy + cx,
            sin_p * rx * ux + cos_p * ry * uy + cy,
        )
    };

    for i in 0..segs {
        let t1 = theta1 + delta * i as f64;
        let t2 = t1 + delta;
        let (s1, c1) = t1.sin_cos();
        let (s2, c2) = t2.sin_cos();
        let cp1 = map(c1 - alpha * s1, s1 + alpha * c1);
        let cp2 = map(c2 + alpha * s2, s2 - alpha * c2);
        let end = if i + 1 == segs { p2 } else { map(c2, s2) };
        out.push(PathCommand::CubicTo {
            c1x: cp1.0 as f32,
            c1y: cp1.1 as f32,
            c2x: cp2.0 as f32,
            c2y: cp2.1 as f32,
            x: end.0 as f32,
            y: end.1 as f32,
        });
    }
}

fn vec_angle(ux: f64, uy: f64, vx: f64, vy: f64) -> f64 {
    let cross = ux * vy - uy * vx;
    let dot = ux * vx + uy * vy;
    cross.atan2(dot)
}

struct Parser<'a> {
    src: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src: src.as_bytes(),
            pos: 0,
        }
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn peek_byte(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn peek_wpf_fill_rule(&self) -> Option<FillRule> {
        let b0 = *self.src.get(self.pos)?;
        let b1 = *self.src.get(self.pos + 1)?;
        let b2 = self.src.get(self.pos + 2).copied();
        if b0 == b'F' && matches!(b2, None | Some(b' ' | b'\t' | b'\r' | b'\n' | b',')) {
            match b1 {
                b'0' => Some(FillRule::EvenOdd),
                b'1' => Some(FillRule::NonZero),
                _ => None,
            }
        } else {
            None
        }
    }

    fn skip_ws_and_commas(&mut self) {
        while let Some(b) = self.peek_byte() {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b',') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn read_flag(&mut self) -> Result<bool, PathParseError> {
        self.skip_ws_and_commas();
        match self.peek_byte() {
            Some(b'0') => {
                self.pos += 1;
                Ok(false)
            }
            Some(b'1') => {
                self.pos += 1;
                Ok(true)
            }
            _ => Err(self.err("expected arc flag '0' or '1'")),
        }
    }

    fn read_number(&mut self) -> Result<f64, PathParseError> {
        self.skip_ws_and_commas();
        let start = self.pos;

        if matches!(self.peek_byte(), Some(b'+' | b'-')) {
            self.pos += 1;
        }

        let mut saw_digit = false;
        while matches!(self.peek_byte(), Some(b'0'..=b'9')) {
            saw_digit = true;
            self.pos += 1;
        }

        if self.peek_byte() == Some(b'.') {
            self.pos += 1;
            while matches!(self.peek_byte(), Some(b'0'..=b'9')) {
                saw_digit = true;
                self.pos += 1;
            }
        }

        if !saw_digit {
            return Err(self.err("expected numeric coordinate"));
        }

        if matches!(self.peek_byte(), Some(b'e' | b'E')) {
            let exp_pos = self.pos;
            self.pos += 1;
            if matches!(self.peek_byte(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let mut exp_digits = false;
            while matches!(self.peek_byte(), Some(b'0'..=b'9')) {
                exp_digits = true;
                self.pos += 1;
            }
            if !exp_digits {
                self.pos = exp_pos;
            }
        }

        let slice = core::str::from_utf8(&self.src[start..self.pos])
            .map_err(|_| self.err("non-UTF8 bytes in number"))?;
        slice
            .parse::<f64>()
            .map_err(|e| self.err(&format!("invalid float '{slice}': {e}")))
    }

    fn err(&self, msg: &str) -> PathParseError {
        PathParseError {
            offset: self.pos,
            message: msg.to_string(),
        }
    }
}
