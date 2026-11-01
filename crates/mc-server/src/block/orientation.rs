//! vanilla 26.3 `Orientation` (redstone experiments): an (up, front, side bias) frame. Only
//! used when the `minecraft:redstone_experiments` feature is enabled; otherwise orientations are
//! `None` exactly like vanilla's `null`.
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use std::sync::OnceLock;

use mc_protocol::types::Direction;

/// vanilla Direction ordinal (DOWN, UP, NORTH, SOUTH, WEST, EAST).
fn ord(d: Direction) -> usize {
    d as usize
}

fn axis(d: Direction) -> u8 {
    match d {
        Direction::West | Direction::East => 0,
        Direction::Down | Direction::Up => 1,
        Direction::North | Direction::South => 2,
    }
}

/// AxisDirection ordinal: POSITIVE = 0, NEGATIVE = 1
fn axis_dir(d: Direction) -> usize {
    match d {
        Direction::Up | Direction::South | Direction::East => 0,
        _ => 1,
    }
}

fn unit(d: Direction) -> (i32, i32, i32) {
    d.offset()
}

fn nearest(v: (i32, i32, i32)) -> Direction {
    // unit axis vectors only (cross products of perpendicular unit vectors)
    *Direction::ALL.iter().find(|d| unit(**d) == v).expect("axis-aligned vector")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SideBias {
    Left = 0,
    Right = 1,
}

/// One of the 48 orientations (vanilla index).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Orientation(u8);

#[derive(Clone, Copy)]
struct Info {
    up: Direction,
    front: Direction,
    side: Direction,
    bias: SideBias,
    neighbors: [Direction; 6],
    with_front: [u8; 6],
    with_up: [u8; 6],
    with_bias: [u8; 2],
}

/// vanilla: Orientation.generateIndex
fn index(up: Direction, front: Direction, bias: SideBias) -> usize {
    assert_ne!(axis(up), axis(front), "Up-vector and front-vector can not be on the same axis");
    let front_axis_key = if axis(up) == 1 { (axis(front) == 0) as usize } else { (axis(front) == 1) as usize };
    let front_key = (front_axis_key << 1) | axis_dir(front);
    (((ord(up) << 2) + front_key) << 1) + bias as usize
}

fn info_of(up: Direction, front: Direction, bias: SideBias) -> Info {
    let (a, b) = (unit(front), unit(up));
    let right = (a.1 * b.2 - a.2 * b.1, a.2 * b.0 - a.0 * b.2, a.0 * b.1 - a.1 * b.0);
    let side = nearest(right);
    let side = if bias == SideBias::Right { side } else { side.opposite() };
    Info {
        up,
        front,
        side,
        bias,
        neighbors: [front.opposite(), front, side, side.opposite(), up.opposite(), up],
        with_front: [0; 6],
        with_up: [0; 6],
        with_bias: [0; 2],
    }
}

fn table() -> &'static [Info; 48] {
    static T: OnceLock<[Info; 48]> = OnceLock::new();
    T.get_or_init(|| {
        let mut t: [Option<Info>; 48] = [None; 48];
        // vanilla: generateContext(new Orientation(UP, NORTH, LEFT)) — iterative equivalent
        let mut todo = vec![(Direction::Up, Direction::North, SideBias::Left)];
        while let Some((up, front, bias)) = todo.pop() {
            let i = index(up, front, bias);
            if t[i].is_some() {
                continue;
            }
            t[i] = Some(info_of(up, front, bias));
            todo.push((up, front, SideBias::Left));
            todo.push((up, front, SideBias::Right));
            for facing in Direction::ALL {
                let mut u = up;
                if facing == up {
                    u = front.opposite();
                }
                if facing == up.opposite() {
                    u = front;
                }
                todo.push((u, facing, bias));
                let mut f = front;
                if facing == front {
                    f = up.opposite();
                }
                if facing == front.opposite() {
                    f = up;
                }
                todo.push((facing, f, bias));
            }
        }
        let mut out: [Info; 48] = std::array::from_fn(|i| t[i].expect("all 48 orientations reachable"));
        for o in out.iter_mut() {
            let Info { up, front, bias, .. } = *o;
            for facing in Direction::ALL {
                let mut u = up;
                if facing == up {
                    u = front.opposite();
                }
                if facing == up.opposite() {
                    u = front;
                }
                o.with_front[ord(facing)] = index(u, facing, bias) as u8;
                let mut f = front;
                if facing == front {
                    f = up.opposite();
                }
                if facing == front.opposite() {
                    f = up;
                }
                o.with_up[ord(facing)] = index(facing, f, bias) as u8;
            }
            o.with_bias = [index(up, front, SideBias::Left) as u8, index(up, front, SideBias::Right) as u8];
        }
        out
    })
}

impl Orientation {
    pub fn of(up: Direction, front: Direction, bias: SideBias) -> Orientation {
        Orientation(index(up, front, bias) as u8)
    }
    pub fn from_index(i: u8) -> Option<Orientation> {
        (i < 48).then_some(Orientation(i))
    }
    pub fn index(self) -> u8 {
        self.0
    }
    fn info(self) -> &'static Info {
        &table()[self.0 as usize]
    }
    pub fn up(self) -> Direction {
        self.info().up
    }
    pub fn front(self) -> Direction {
        self.info().front
    }
    pub fn side(self) -> Direction {
        self.info().side
    }
    pub fn side_bias(self) -> SideBias {
        self.info().bias
    }
    /// vanilla: getDirections (front⁻, front, side, side⁻, up⁻, up)
    pub fn directions(self) -> [Direction; 6] {
        self.info().neighbors
    }
    /// vanilla: getHorizontalDirections (`directions()` off the up axis, in order)
    pub fn horizontal_directions(self) -> [Direction; 4] {
        let n = self.info().neighbors;
        let up = axis(self.up());
        let mut out = [Direction::North; 4];
        let mut i = 0;
        for d in n {
            if axis(d) != up && i < 4 {
                out[i] = d;
                i += 1;
            }
        }
        out
    }
    /// vanilla: getVerticalDirections (`directions()` on the up axis: up⁻, up)
    pub fn vertical_directions(self) -> [Direction; 2] {
        [self.up().opposite(), self.up()]
    }
    pub fn with_front(self, front: Direction) -> Orientation {
        Orientation(self.info().with_front[ord(front)])
    }
    pub fn with_up(self, up: Direction) -> Orientation {
        Orientation(self.info().with_up[ord(up)])
    }
    pub fn with_side_bias(self, b: SideBias) -> Orientation {
        Orientation(self.info().with_bias[b as usize])
    }
    pub fn with_mirror(self) -> Orientation {
        self.with_side_bias(if self.side_bias() == SideBias::Left { SideBias::Right } else { SideBias::Left })
    }
    /// vanilla: withFrontPreserveUp
    pub fn with_front_preserve_up(self, front: Direction) -> Orientation {
        if axis(front) == axis(self.up()) { self } else { self.with_front(front) }
    }
    /// vanilla: withFrontAdjustSideBias
    pub fn with_front_adjust_side_bias(self, front: Direction) -> Orientation {
        let w = self.with_front(front);
        if self.front() == w.side() { w.with_mirror() } else { w }
    }
    /// vanilla: Orientation.random(rand) = ORIENTATIONS[rand.nextInt(48)]
    pub fn random(index: i32) -> Orientation {
        Orientation(index.rem_euclid(48) as u8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indices_and_frames() {
        let o = Orientation::of(Direction::Up, Direction::North, SideBias::Left);
        // up=UP(1): (((1 << 2) + ((0 << 1) | NEGATIVE=1)) << 1) + 0 = 10
        assert_eq!(o.index(), 10);
        assert_eq!(o.up(), Direction::Up);
        assert_eq!(o.front(), Direction::North);
        // north × up = (0,0,-1)×(0,1,0) = (1,0,0) = east; LEFT bias → west
        assert_eq!(o.side(), Direction::West);
        assert_eq!(o.with_front(Direction::Up).up(), Direction::South);
        for i in 0..48 {
            let o = Orientation::from_index(i).unwrap();
            assert_eq!(o.with_front(o.front()), o);
            assert_eq!(o.with_up(o.up()), o);
            assert_eq!(o.with_mirror().with_mirror(), o);
        }
    }
}
