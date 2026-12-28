// Warm charcoal surfaces, orange actions.
pub const BG: u32 = 0x181716;
pub const FIELD: u32 = 0x24211f;
pub const EDGE: u32 = 0x3a3430;
pub const LINE: u32 = 0x2d2825;
pub const INK: u32 = 0xf2ece6;
pub const SECONDARY: u32 = 0xa69c93;
pub const ACCENT: u32 = 0xff7910;
pub const HOVER: u32 = 0xff9138;
pub const ALERT: u32 = 0xff655a;

pub fn action_color(progress: u32) -> u32 {
    let p = progress.min(100);
    [16, 8, 0].into_iter().fold(0, |rgb, shift| {
        let a = (ACCENT >> shift) & 255;
        let b = (HOVER >> shift) & 255;
        rgb | (((a * (100 - p) + b * p + 50) / 100) << shift)
    })
}

#[test]
fn primary_button_endpoints() {
    assert_eq!(action_color(0), ACCENT);
    assert_eq!(action_color(100), HOVER);
}
