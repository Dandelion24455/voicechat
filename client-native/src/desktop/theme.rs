// Orange/black pair and dark surface mixes from client-react/src/hooks/useTheme.ts.
pub const BG: u32 = 0x1a1a1a;
pub const FIELD: u32 = 0x482d18;
pub const LINE: u32 = FIELD;
pub const INK: u32 = 0xff7910;
pub const SECONDARY: u32 = 0xa35314;
pub const ACCENT: u32 = INK;
pub const HOVER: u32 = 0xff9036;
pub const ALERT: u32 = 0xff9966;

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
