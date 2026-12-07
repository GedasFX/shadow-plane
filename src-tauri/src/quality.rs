use crate::ffmpeg::Probe;
use rusqlite::{Connection, OptionalExtension};

pub const SVT_AV1: &str = "svt-av1";

const MIN_SETTING: f64 = 20.0;
const MAX_SETTING: f64 = 58.0;
// A fit flatter than this (VMAF points per setting step) can't be inverted safely.
const FLATEST_SLOPE: f64 = 0.05;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BppBand {
    Lean,
    Mid,
    Rich,
    Extreme,
}

impl BppBand {
    pub fn of(bpp: f64) -> BppBand {
        match bpp {
            b if b < 0.12 => BppBand::Lean,
            b if b < 0.30 => BppBand::Mid,
            b if b < 0.70 => BppBand::Rich,
            _ => BppBand::Extreme,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            BppBand::Lean => "lean",
            BppBand::Mid => "mid",
            BppBand::Rich => "rich",
            BppBand::Extreme => "extreme",
        }
    }

    // VMAF points per setting step, measured on ladders in the legacy app: (mean, 1% low).
    fn slopes(self) -> (f64, f64) {
        match self {
            BppBand::Lean => (0.37, 1.14),
            BppBand::Mid => (0.57, 0.96),
            BppBand::Rich => (0.62, 1.10),
            BppBand::Extreme => (0.47, 0.56),
        }
    }

    // Deliberately aggressive: an unknown kind of clip starts small and measurement corrects it upward.
    fn setting(self) -> f64 {
        match self {
            BppBand::Lean => 52.0,
            BppBand::Mid => 48.0,
            BppBand::Rich => 46.0,
            BppBand::Extreme => 48.0,
        }
    }
}

// The output's height tier.
pub fn tier(height: i64) -> i64 {
    match height {
        ..=533 => 480,
        534..=800 => 720,
        801..=1200 => 1080,
        1201..=1600 => 1440,
        _ => 2160,
    }
}

// What makes a clip as expensive to encode as its measured kin.
#[derive(Debug, Clone, PartialEq)]
pub struct Key {
    pub encoder: &'static str,
    pub game: String,
    pub tier: i64,
    pub bpp_band: BppBand,
}

// `output_height` sets the tier; the source's own size and unrounded rate set the bits per pixel.
pub fn key(encoder: &'static str, game: &str, output_height: i64, source: &Probe) -> Key {
    let pixels_per_second = (source.width * source.height) as f64 * source.fps;

    Key {
        encoder,
        game: game.to_owned(),
        tier: tier(output_height),
        bpp_band: BppBand::of(source.video_bps as f64 / pixels_per_second),
    }
}

// The VMAF range an encode must land in: the mean inside lo..hi, the 1% low above the floor.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Band {
    pub lo: f64,
    pub hi: f64,
    pub p1_floor: f64,
}

pub const DEFAULT_BAND: Band = Band {
    lo: 89.0,
    hi: 92.0,
    p1_floor: 76.0,
};

impl Band {
    // Ordered, clamped to 30-100, never zero-wide: a band of no width can't be hit.
    pub fn new(lo: f64, hi: f64, p1_floor: f64) -> Band {
        let round = |v: f64| (v * 100.0).round() / 100.0;
        let (lo, hi) = (lo.clamp(30.0, 100.0), hi.clamp(30.0, 100.0));
        let (lo, mut hi) = if hi < lo { (hi, lo) } else { (lo, hi) };
        if hi - lo < 0.5 {
            hi = (lo + 0.5).min(100.0);
        }

        Band {
            lo: round(lo),
            hi: round(hi),
            p1_floor: round(p1_floor.clamp(0.0, 100.0)),
        }
    }

    pub fn mid(&self) -> f64 {
        ((self.lo + self.hi) / 2.0 * 100.0).round() / 100.0
    }
}

// The video's own band, else its game's target, else the default target's, else the built-in one.
pub fn band(conn: &Connection, source: &str, game: &str) -> rusqlite::Result<Band> {
    let own = conn
        .query_row(
            "SELECT band_lo, band_hi, p1_floor FROM decision WHERE source = ?1 AND band_lo IS NOT NULL",
            [source],
            band_row,
        )
        .optional()?;
    let target = |game: &str| {
        conn.query_row(
            "SELECT band_lo, band_hi, p1_floor FROM quality_target WHERE game = ?1",
            [game],
            band_row,
        )
        .optional()
    };

    if let Some(own) = own {
        return Ok(own);
    }

    Ok(match target(game)? {
        Some(game) => game,
        None => target("")?.unwrap_or(DEFAULT_BAND),
    })
}

fn band_row(row: &rusqlite::Row) -> rusqlite::Result<Band> {
    Ok(Band::new(row.get(0)?, row.get(1)?, row.get(2)?))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub setting: f64,
    pub mean: f64,
    pub p1: f64,
}

// The key's measurements, oldest first; none when its profile doesn't exist yet.
pub fn points(conn: &Connection, key: &Key) -> rusqlite::Result<Vec<Point>> {
    let mut rows = conn.prepare(
        "SELECT m.setting, m.vmaf_mean, m.vmaf_p1
         FROM quality_measurement m JOIN quality_profile p ON p.id = m.profile_id
         WHERE p.encoder = ?1 AND p.game = ?2 AND p.tier = ?3 AND p.bpp_band = ?4
         ORDER BY m.measured_at, m.id",
    )?;
    let points = rows.query_map(
        (key.encoder, &key.game, key.tier, key.bpp_band.name()),
        |row| {
            Ok(Point {
                setting: row.get(0)?,
                mean: row.get(1)?,
                p1: row.get(2)?,
            })
        },
    )?;

    points.collect()
}

// The settings a job has been measured at.
pub fn job_settings(conn: &Connection, job_id: i64) -> rusqlite::Result<Vec<f64>> {
    let mut rows = conn.prepare("SELECT setting FROM quality_measurement WHERE job_id = ?1")?;
    let settings = rows.query_map([job_id], |row| row.get(0))?;

    settings.collect()
}

// A job's measured encode becomes a point of its profile; the profile is made with its first one.
pub fn record(
    conn: &Connection,
    key: &Key,
    job_id: i64,
    mbps: f64,
    point: &Point,
    now: &str,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO quality_profile (encoder, game, tier, bpp_band) VALUES (?1, ?2, ?3, ?4)",
        (key.encoder, &key.game, key.tier, key.bpp_band.name()),
    )?;
    conn.execute(
        "INSERT INTO quality_measurement (profile_id, setting, mbps, vmaf_mean, vmaf_p1, measured_at, job_id)
         VALUES ((SELECT id FROM quality_profile WHERE encoder = ?1 AND game = ?2 AND tier = ?3 AND bpp_band = ?4),
                 ?5, ?6, ?7, ?8, ?9, ?10)",
        (
            key.encoder,
            &key.game,
            key.tier,
            key.bpp_band.name(),
            point.setting,
            mbps,
            point.mean,
            point.p1,
            now,
            job_id,
        ),
    )?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum How {
    // A fit over two or more points.
    Fit,
    // The latest point, shifted by the bpp band's default slopes.
    Shift,
    // No usable measurement: the bpp band's default setting.
    Default,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Prediction {
    pub setting: f64,
    pub how: How,
}

// The setting the key's measurements say lands in the band; both the mean and the 1% low must.
pub fn predict(points: &[Point], band: Band, bpp_band: BppBand) -> Prediction {
    let setting = |how, raw: f64| Prediction {
        setting: raw.round().clamp(MIN_SETTING, MAX_SETTING),
        how,
    };

    let fits = [
        solve(points, |p| p.mean, band.mid()),
        solve(points, |p| p.p1, band.p1_floor),
    ];
    if let Some(lowest) = fits.into_iter().flatten().reduce(f64::min) {
        return setting(How::Fit, lowest);
    }

    if let Some(last) = points.last() {
        let (mean_slope, p1_slope) = bpp_band.slopes();
        let for_mean = last.setting - (band.mid() - last.mean) / mean_slope;
        let for_p1 = last.setting - (band.p1_floor - last.p1) / p1_slope;
        return setting(How::Shift, for_mean.min(for_p1));
    }

    setting(How::Default, bpp_band.setting())
}

// A least-squares line of the metric over the setting: (slope, mean setting, mean metric); None under
// two points, with every point at one setting, or too flat to invert.
fn fit(points: &[Point], metric: impl Fn(&Point) -> f64) -> Option<(f64, f64, f64)> {
    if points.len() < 2 {
        return None;
    }

    let n = points.len() as f64;
    let mean_x = points.iter().map(|p| p.setting).sum::<f64>() / n;
    let mean_y = points.iter().map(&metric).sum::<f64>() / n;
    let (mut num, mut den) = (0.0, 0.0);
    for p in points {
        num += (p.setting - mean_x) * (metric(p) - mean_y);
        den += (p.setting - mean_x).powi(2);
    }
    if den == 0.0 {
        return None;
    }

    let slope = num / den;
    (slope <= -FLATEST_SLOPE).then_some((slope, mean_x, mean_y))
}

fn solve(points: &[Point], metric: impl Fn(&Point) -> f64, target: f64) -> Option<f64> {
    let (slope, mean_x, mean_y) = fit(points, metric)?;

    Some(mean_x + (target - mean_y) / slope)
}

// VMAF points lost per setting step, (mean, 1% low): the key's own fit where it has one, else the bpp
// band's measured defaults.
pub fn slopes(points: &[Point], bpp_band: BppBand) -> (f64, f64) {
    let (mean, p1) = bpp_band.slopes();

    (
        fit(points, |p| p.mean).map_or(mean, |(slope, ..)| -slope),
        fit(points, |p| p.p1).map_or(p1, |(slope, ..)| -slope),
    )
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Grade {
    // Inside the band.
    Green,
    // Under it: the mean, or the 1% low under its floor.
    Low,
    // The mean over it: quality paid for and not needed.
    High,
}

impl Grade {
    pub fn name(self) -> &'static str {
        match self {
            Grade::Green => "green",
            Grade::Low => "low",
            Grade::High => "high",
        }
    }
}

// The floor is one-sided: a high 1% low is fine.
pub fn grade(mean: f64, p1: f64, band: Band) -> Grade {
    if p1 < band.p1_floor || mean < band.lo {
        Grade::Low
    } else if mean > band.hi {
        Grade::High
    } else {
        Grade::Green
    }
}

// The cap on one step: a smaller one made trimming crawl.
const MAX_STEP: f64 = 14.0;

// The setting to try after a measurement, by the slopes of `slopes`; None for a green one, when it
// lands on the current setting (a range end) or on one already `tried`.
pub fn next_setting(
    grade: Grade,
    setting: f64,
    (mean, p1): (f64, f64),
    band: Band,
    (mean_slope, p1_slope): (f64, f64),
    tried: &[f64],
) -> Option<f64> {
    let next = match grade {
        Grade::Green => return None,
        Grade::Low => {
            let need = ((band.mid() - mean) / mean_slope).max((band.p1_floor - p1) / p1_slope);
            let step = need.ceil().clamp(1.0, MAX_STEP);
            (setting - step).max(MIN_SETTING)
        }
        Grade::High => {
            let step = ((mean - band.mid()) / mean_slope)
                .floor()
                .clamp(1.0, MAX_STEP);
            (setting + step).min(MAX_SETTING)
        }
    };

    (next != setting && !tried.contains(&next)).then_some(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn point(setting: f64, mean: f64, p1: f64) -> Point {
        Point { setting, mean, p1 }
    }

    const BAND: Band = Band {
        lo: 90.0,
        hi: 93.0,
        p1_floor: 77.0,
    };

    #[test]
    fn a_fit_over_two_points_solves_the_mean_for_the_bands_midpoint() {
        // Mean 90 at 30, slope -1: 90 is the midpoint. The 1% low is flat, so only the mean counts.
        let points = [point(30.0, 90.0, 99.0), point(40.0, 80.0, 99.0)];
        let band = Band::new(88.0, 92.0, 50.0);

        assert_eq!(
            predict(&points, band, BppBand::Mid),
            Prediction {
                setting: 30.0,
                how: How::Fit
            }
        );
    }

    #[test]
    fn the_lower_setting_wins_when_the_one_percent_low_binds() {
        // Mean slope -0.4 from 88 at 40: 91.5 at 31.25. 1% low slope -1 from 70 at 40: 77 at 33, 85 at 25.
        let points = [
            point(30.0, 92.0, 80.0),
            point(40.0, 88.0, 70.0),
            point(50.0, 84.0, 60.0),
        ];

        assert_eq!(predict(&points, BAND, BppBand::Mid).setting, 31.0);
        let strict = Band::new(90.0, 93.0, 85.0);
        assert_eq!(predict(&points, strict, BppBand::Mid).setting, 25.0);
    }

    #[test]
    fn a_fit_is_rounded_and_kept_within_the_range() {
        // Both targets lie at about 8: below the range.
        let low = [point(20.0, 80.0, 70.0), point(22.0, 78.0, 68.0)];
        assert_eq!(predict(&low, BAND, BppBand::Mid).setting, 20.0);

        let high = [point(30.0, 95.0, 90.0), point(40.0, 94.0, 89.0)];
        assert_eq!(predict(&high, BAND, BppBand::Mid).setting, 58.0);
    }

    #[test]
    fn a_fit_too_flat_to_invert_falls_back_to_the_latest_point() {
        // Both slopes -0.02: flatter than 0.05, so the latest point shifts by the band's slopes.
        let points = [point(30.0, 90.4, 80.4), point(40.0, 90.2, 80.2)];
        let got = predict(&points, BAND, BppBand::Mid);

        assert_eq!(got.how, How::Shift);
    }

    #[test]
    fn two_points_at_one_setting_are_not_a_fit() {
        let points = [point(40.0, 90.0, 80.0), point(40.0, 91.0, 81.0)];

        assert_eq!(predict(&points, BAND, BppBand::Mid).how, How::Shift);
    }

    #[test]
    fn one_point_shifts_by_the_bpp_bands_default_slopes() {
        // Mid slopes 0.57 and 0.96. Mean: 40 - (91.5 - 85.5) / 0.57 = 29.5. 1% low: 40 - (77 - 71) / 0.96
        // = 33.75. The mean binds.
        let got = predict(&[point(40.0, 85.5, 71.0)], BAND, BppBand::Mid);

        assert_eq!(
            got,
            Prediction {
                setting: 29.0,
                how: How::Shift
            }
        );
    }

    #[test]
    fn a_point_that_overshoots_moves_the_setting_up_and_the_1_percent_low_can_bind() {
        // Mean 96 against 91.5: 40 + 4.5 / 0.57 = 47.9. 1% low 70 against 77: 40 - 7 / 0.96 = 32.7.
        let got = predict(&[point(40.0, 96.0, 70.0)], BAND, BppBand::Mid);

        assert_eq!(got.setting, 33.0);
    }

    #[test]
    fn no_points_give_the_bpp_bands_default_setting() {
        let default = |band| predict(&[], BAND, band);

        assert_eq!(default(BppBand::Lean).setting, 52.0);
        assert_eq!(default(BppBand::Mid).setting, 48.0);
        assert_eq!(default(BppBand::Rich).setting, 46.0);
        assert_eq!(default(BppBand::Extreme).setting, 48.0);
        assert_eq!(default(BppBand::Mid).how, How::Default);
    }

    #[test]
    fn a_grade_is_low_under_the_band_or_the_floor_high_over_it_else_green() {
        // BAND: mean 90 to 93, 1% low floor 77.
        assert_eq!(grade(91.0, 80.0, BAND), Grade::Green);
        assert_eq!(grade(90.0, 77.0, BAND), Grade::Green);
        assert_eq!(grade(93.0, 77.0, BAND), Grade::Green);
        assert_eq!(grade(89.9, 80.0, BAND), Grade::Low);
        assert_eq!(grade(91.0, 76.9, BAND), Grade::Low);
        assert_eq!(grade(93.1, 80.0, BAND), Grade::High);
    }

    #[test]
    fn the_floor_is_one_sided_and_binds_before_a_high_mean() {
        assert_eq!(grade(91.0, 99.0, BAND), Grade::Green);
        assert_eq!(grade(95.0, 70.0, BAND), Grade::Low);
    }

    // Midpoint 91.5, floor 77; slopes 0.5 (mean) and 1.0 (1% low).
    const SLOPES: (f64, f64) = (0.5, 1.0);

    fn next(grade: Grade, setting: f64, scores: (f64, f64)) -> Option<f64> {
        next_setting(grade, setting, scores, BAND, SLOPES, &[])
    }

    #[test]
    fn a_low_clip_steps_down_by_what_the_mean_needs() {
        // (91.5 - 87.5) / 0.5 = 8; the 1% low is above its floor.
        assert_eq!(next(Grade::Low, 50.0, (87.5, 80.0)), Some(42.0));
    }

    #[test]
    fn a_low_clip_steps_down_by_what_the_1_percent_low_needs_when_that_is_more() {
        // Mean: (91.5 - 90.5) / 0.5 = 2. 1% low: (77 - 70) / 1.0 = 7.
        assert_eq!(next(Grade::Low, 50.0, (90.5, 70.0)), Some(43.0));
    }

    #[test]
    fn a_low_step_rounds_up_is_at_least_one_and_at_most_fourteen() {
        // (91.5 - 89.8) / 0.5 = 3.4 up to 4.
        assert_eq!(next(Grade::Low, 50.0, (89.8, 80.0)), Some(46.0));
        // The mean needs 0; the 1% low 0.1 up to 1.
        assert_eq!(next(Grade::Low, 50.0, (91.5, 76.9)), Some(49.0));
        // (91.5 - 70) / 0.5 = 43, capped.
        assert_eq!(next(Grade::Low, 50.0, (70.0, 80.0)), Some(36.0));
    }

    #[test]
    fn a_high_clip_steps_up_by_what_the_mean_allows_rounded_down() {
        // (93.6 - 91.5) / 0.5 = 4.2 down to 4.
        assert_eq!(next(Grade::High, 50.0, (93.6, 90.0)), Some(54.0));
        // (93.2 - 91.5) / 3.0 = 0.57 down to 0, held at 1.
        let slow = next_setting(Grade::High, 50.0, (93.2, 90.0), BAND, (3.0, 1.0), &[]);
        assert_eq!(slow, Some(51.0));
        // (100 - 91.5) / 0.5 = 17, capped.
        assert_eq!(next(Grade::High, 40.0, (100.0, 90.0)), Some(54.0));
    }

    #[test]
    fn the_next_setting_stays_in_range_and_none_lands_on_the_end() {
        // 22 - 14 = 8, held at 20.
        assert_eq!(next(Grade::Low, 22.0, (70.0, 80.0)), Some(20.0));
        assert_eq!(next(Grade::Low, 20.0, (70.0, 80.0)), None);
        // 56 + 14 = 70, held at 58.
        assert_eq!(next(Grade::High, 56.0, (100.0, 90.0)), Some(58.0));
        assert_eq!(next(Grade::High, 58.0, (100.0, 90.0)), None);
    }

    #[test]
    fn a_setting_the_job_measured_is_not_tried_again_and_green_has_none() {
        let tried = [42.0, 50.0];
        let low = next_setting(Grade::Low, 50.0, (87.5, 80.0), BAND, SLOPES, &tried);
        assert_eq!(low, None);
        assert_eq!(next(Grade::Green, 50.0, (91.0, 80.0)), None);
    }

    #[test]
    fn the_slopes_are_the_fits_where_the_points_have_one_else_the_bpp_bands() {
        // Mean 92 at 40 and 84 at 50: 0.8 a step; 1% low 85 and 75: 1.0.
        let steep = [point(40.0, 92.0, 85.0), point(50.0, 84.0, 75.0)];
        assert_eq!(slopes(&steep, BppBand::Mid), (0.8, 1.0));
        // A flat mean can't be inverted: mid's 0.57 stands in.
        let flat = [point(40.0, 90.0, 85.0), point(50.0, 90.0, 75.0)];
        assert_eq!(slopes(&flat, BppBand::Mid), (0.57, 1.0));
        assert_eq!(slopes(&[], BppBand::Lean), (0.37, 1.14));
    }

    #[test]
    fn the_tier_changes_at_the_legacy_heights() {
        let tiers: Vec<_> = [533, 534, 800, 801, 1200, 1201, 1600, 1601, 2160]
            .map(tier)
            .into();

        assert_eq!(tiers, [480, 720, 720, 1080, 1080, 1440, 1440, 2160, 2160]);
    }

    #[test]
    fn the_bpp_band_changes_at_the_legacy_thresholds() {
        let bands: Vec<_> = [0.0, 0.119, 0.12, 0.299, 0.30, 0.699, 0.70]
            .map(|bpp| BppBand::of(bpp).name())
            .into();

        assert_eq!(
            bands,
            ["lean", "lean", "mid", "mid", "rich", "rich", "extreme"]
        );
    }

    #[test]
    fn the_key_takes_the_tier_from_the_output_and_the_rate_from_the_source() {
        let source = Probe {
            duration_s: 60.0,
            width: 2560,
            height: 1440,
            fps: 60000.0 / 1001.0,
            // 0.2 bits per pixel at 59.94 fps.
            video_bps: (2560.0 * 1440.0 * 60000.0 / 1001.0 * 0.2) as i64,
        };
        let key = key(SVT_AV1, "PEAK", 1080, &source);

        assert_eq!(
            key,
            Key {
                encoder: SVT_AV1,
                game: "PEAK".into(),
                tier: 1080,
                bpp_band: BppBand::Mid
            }
        );
    }

    #[test]
    fn a_band_is_ordered_clamped_and_never_zero_wide() {
        assert_eq!(Band::new(93.0, 90.0, 77.0), Band::new(90.0, 93.0, 77.0));
        assert_eq!(
            Band::new(10.0, 120.0, 140.0),
            Band {
                lo: 30.0,
                hi: 100.0,
                p1_floor: 100.0
            }
        );
        assert_eq!(Band::new(90.0, 90.0, 77.0).hi, 90.5);
        assert_eq!(Band::new(100.0, 100.0, 77.0).hi, 100.0);
        assert_eq!(Band::new(89.0, 92.0, 76.0).mid(), 90.5);
    }

    fn target(conn: &Connection, game: &str, band: (f64, f64, f64)) {
        conn.execute(
            "INSERT INTO quality_target (game, band_lo, band_hi, p1_floor, edited_at) VALUES (?1, ?2, ?3, ?4, 'then')",
            (game, band.0, band.1, band.2),
        )
        .unwrap();
    }

    fn decide(conn: &Connection, band: &str) {
        conn.execute_batch(&format!(
            "INSERT INTO decision (source, action, decided_at, band_lo, band_hi, p1_floor)
             VALUES ('PEAK/a.mp4', 'queue', 'then', {band})"
        ))
        .unwrap();
    }

    #[test]
    fn the_band_falls_back_from_the_video_to_its_game_to_the_default_target_to_the_built_in() {
        let conn = db::memory();
        let band_of = |conn: &Connection| band(conn, "PEAK/a.mp4", "PEAK").unwrap();
        assert_eq!(band_of(&conn), DEFAULT_BAND);

        target(&conn, "", (88.0, 91.0, 75.0));
        assert_eq!(band_of(&conn), Band::new(88.0, 91.0, 75.0));

        target(&conn, "PEAK", (92.0, 95.0, 79.0));
        target(&conn, "Other", (50.0, 60.0, 40.0));
        assert_eq!(band_of(&conn), Band::new(92.0, 95.0, 79.0));

        decide(&conn, "NULL, NULL, NULL");
        assert_eq!(band_of(&conn), Band::new(92.0, 95.0, 79.0));

        conn.execute("DELETE FROM decision", []).unwrap();
        decide(&conn, "94, 91, 80");
        assert_eq!(band_of(&conn), Band::new(91.0, 94.0, 80.0));
    }

    #[test]
    fn the_points_are_the_exact_keys_oldest_first() {
        let conn = db::memory();
        conn.execute_batch(
            "INSERT INTO quality_profile (id, encoder, game, tier, bpp_band) VALUES
               (1, 'svt-av1', 'PEAK', 1440, 'mid'), (2, 'svt-av1', 'PEAK', 1080, 'mid'),
               (3, 'nvenc-av1', 'PEAK', 1440, 'mid');
             INSERT INTO quality_measurement (profile_id, setting, mbps, vmaf_mean, vmaf_p1, measured_at) VALUES
               (1, 44, 5, 90, 80, '2026-01-02'), (1, 40, 6, 92, 82, '2026-01-01'),
               (2, 30, 6, 99, 99, '2026-01-01'), (3, 30, 6, 99, 99, '2026-01-01');",
        )
        .unwrap();
        let key = Key {
            encoder: SVT_AV1,
            game: "PEAK".into(),
            tier: 1440,
            bpp_band: BppBand::Mid,
        };

        assert_eq!(
            points(&conn, &key).unwrap(),
            [point(40.0, 92.0, 82.0), point(44.0, 90.0, 80.0)]
        );
        let unknown = Key {
            game: "Other".into(),
            ..key
        };
        assert_eq!(points(&conn, &unknown).unwrap(), []);
    }
}
