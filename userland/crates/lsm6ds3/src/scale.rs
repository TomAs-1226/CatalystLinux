//! Turning what the IIO sysfs files say into SI units. Pure: no file access.
//!
//! The IIO ABI (Documentation/ABI/testing/sysfs-bus-iio) says a processed
//! value is `(raw + offset) * scale`, in the channel type's unit:
//!
//! | channel | unit after scaling |
//! |---|---|
//! | `in_accel_*` | m/s² |
//! | `in_anglvel_*` | rad/s |
//! | `in_temp*` | milli-degrees Celsius |
//!
//! st_lsm6dsx publishes `in_accel_scale` / `in_anglvel_scale` (one per type,
//! not per axis) and no offset; the per-axis forms are accepted too, so a
//! different driver build still reads right.

/// A number as a sysfs attribute writes it (`"0.000598"`, `"104.000000"`,
/// `"-12\n"`). `None` for empty text, words, and infinities.
pub fn parse_number(text: &str) -> Option<f64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    t.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// The IIO ABI's `(raw + offset) * scale`.
pub fn to_si(raw: f64, offset: f64, scale: f64) -> f64 {
    (raw + offset) * scale
}

/// A temperature channel in °C: IIO reports milli-degrees.
pub fn temp_c(raw: f64, offset: f64, scale: f64) -> f64 {
    to_si(raw, offset, scale) / 1000.0
}

/// A `*_available` list (`"12.5 26 52 104 208"`), keeping each value's text
/// as written so writing one back sends exactly what the driver listed.
pub fn parse_available(text: &str) -> Vec<(f64, String)> {
    text.split_whitespace()
        .filter_map(|w| parse_number(w).map(|v| (v, w.to_owned())))
        .collect()
}

/// The rate to ask for: the slowest available one at or above `wanted_hz`,
/// or the fastest there is when `wanted_hz` is beyond them all. `None` when
/// nothing is available or `wanted_hz` is not a positive number.
pub fn pick_frequency(available: &[(f64, String)], wanted_hz: f64) -> Option<&(f64, String)> {
    if !(wanted_hz.is_finite() && wanted_hz > 0.0) {
        return None;
    }
    // A sysfs list is short; tolerate a value printed with rounding
    // ("104.000000" for a wanted 104) by a part-per-million margin.
    let at_least = available
        .iter()
        .filter(|(v, _)| *v >= wanted_hz * (1.0 - 1e-6))
        .min_by(|a, b| a.0.total_cmp(&b.0));
    at_least.or_else(|| available.iter().max_by(|a, b| a.0.total_cmp(&b.0)))
}

/// The available rate nearest `wanted_hz` (the faster of two equally near).
/// `None` when nothing is available or `wanted_hz` is not a positive number.
pub fn nearest_frequency(available: &[(f64, String)], wanted_hz: f64) -> Option<&(f64, String)> {
    if !(wanted_hz.is_finite() && wanted_hz > 0.0) {
        return None;
    }
    available
        .iter()
        .min_by(|a, b| (a.0 - wanted_hz).abs().total_cmp(&(b.0 - wanted_hz).abs()).then(b.0.total_cmp(&a.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sysfs_numbers_parse() {
        assert_eq!(parse_number("0.000598\n"), Some(0.000598));
        assert_eq!(parse_number(" -12 "), Some(-12.0));
        assert_eq!(parse_number("104.000000"), Some(104.0));
        assert_eq!(parse_number(""), None);
        assert_eq!(parse_number("abc"), None);
        assert_eq!(parse_number("inf"), None);
    }

    #[test]
    fn accel_raw_scales_to_metres_per_second_squared() {
        // ±2 g full scale: 0.061 mg/LSB = 0.000598 m/s² per count. 1 g level
        // is 16393 counts.
        let g = to_si(16393.0, 0.0, 0.000598);
        assert!((g - 9.803).abs() < 0.01, "{g}");
    }

    #[test]
    fn gyro_raw_scales_to_radians_per_second() {
        // ±245 dps: 8.75 mdps/LSB = 0.000152716 rad/s per count. 90 °/s:
        let w = to_si(10286.0, 0.0, 0.000152716);
        assert!((w - std::f64::consts::FRAC_PI_2).abs() < 0.002, "{w}");
    }

    #[test]
    fn offset_is_added_before_scaling() {
        assert_eq!(to_si(10.0, -2.0, 0.5), 4.0);
        // A temperature channel: (raw + offset) * scale is milli-°C.
        assert!((temp_c(400.0, 6400.0, 3.90625) - 26.5625).abs() < 1e-9);
    }

    #[test]
    fn frequency_choice() {
        let avail = parse_available("12.500000 26.000000 52.000000 104.000000 208.000000\n");
        assert_eq!(avail.len(), 5);
        assert_eq!(pick_frequency(&avail, 104.0).unwrap().1, "104.000000");
        assert_eq!(pick_frequency(&avail, 100.0).unwrap().1, "104.000000");
        assert_eq!(pick_frequency(&avail, 105.0).unwrap().1, "208.000000");
        assert_eq!(pick_frequency(&avail, 5000.0).unwrap().1, "208.000000");
        assert_eq!(pick_frequency(&avail, 1.0).unwrap().1, "12.500000");
        assert!(pick_frequency(&avail, 0.0).is_none());
        assert!(pick_frequency(&avail, f64::NAN).is_none());
        assert!(pick_frequency(&[], 104.0).is_none());
    }

    #[test]
    fn nearest_frequency_choice() {
        let avail = parse_available("12.500 26.000 52.000 104.000 208.000 416.000\n");
        assert_eq!(nearest_frequency(&avail, 416.0).unwrap().1, "416.000");
        assert_eq!(nearest_frequency(&avail, 400.0).unwrap().1, "416.000");
        assert_eq!(nearest_frequency(&avail, 150.0).unwrap().1, "104.000");
        assert_eq!(nearest_frequency(&avail, 156.0).unwrap().1, "208.000", "a tie goes to the faster");
        assert_eq!(nearest_frequency(&avail, 6664.0).unwrap().1, "416.000");
        assert_eq!(nearest_frequency(&avail, 1.0).unwrap().1, "12.500");
        assert!(nearest_frequency(&avail, 0.0).is_none());
        assert!(nearest_frequency(&avail, f64::INFINITY).is_none());
        assert!(nearest_frequency(&[], 416.0).is_none());
    }
}
