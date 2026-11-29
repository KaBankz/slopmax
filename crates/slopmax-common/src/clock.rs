//! How a clock on the wall reads where slopmax runs: `14:05` through the
//! day, or `2:05 PM` in two halves, as the person's locale writes times.
//! Every time slopmax shows goes through here, so the terminal and the
//! dashboard (which asks the browser the same question) read alike.

use std::sync::OnceLock;

use crate::time::Timestamp;

/// How times of day are written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Clock {
    /// `14:05`.
    #[default]
    H24,
    /// `2:05 PM`.
    H12,
}

impl Clock {
    /// The clock of this machine's locale: on Unix the first of `LC_ALL`,
    /// `LC_TIME` and `LANG` that is set, on Windows the user's time format.
    /// A locale that names no region, such as `C.UTF-8`, reads 24 hours.
    pub fn local() -> Self {
        static LOCAL: OnceLock<Clock> = OnceLock::new();
        *LOCAL.get_or_init(|| {
            #[cfg(windows)]
            if let Some(clock) = windows_clock() {
                return clock;
            }
            let var = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
            var("LC_ALL")
                .or_else(|| var("LC_TIME"))
                .or_else(|| var("LANG"))
                .map_or(Self::H24, |locale| Self::of_locale(&locale))
        })
    }

    /// The clock a POSIX locale name such as `en_US.UTF-8` writes times
    /// with: 12 hours where the locale's own time format has them (as
    /// CLDR, which browsers follow, says), else 24.
    pub fn of_locale(locale: &str) -> Self {
        let name = locale.split(['.', '@']).next().unwrap_or_default();
        if TWELVE_HOURS.binary_search(&name).is_ok() {
            Self::H12
        } else {
            Self::H24
        }
    }

    /// `14:05`, or `2:05 PM`.
    pub fn hm(self, hour: u32, minute: u32) -> String {
        match self {
            Self::H24 => format!("{hour:02}:{minute:02}"),
            Self::H12 => format!("{}:{minute:02} {}", twelve(hour), half(hour)),
        }
    }

    /// `14:05:09`, or `2:05:09 PM`.
    pub fn hms(self, hour: u32, minute: u32, second: u32) -> String {
        match self {
            Self::H24 => format!("{hour:02}:{minute:02}:{second:02}"),
            Self::H12 => format!("{}:{minute:02}:{second:02} {}", twelve(hour), half(hour)),
        }
    }

    /// The start of an hour: `14:00`, or `2 PM`.
    pub fn hour(self, hour: u32) -> String {
        match self {
            Self::H24 => format!("{hour:02}:00"),
            Self::H12 => format!("{} {}", twelve(hour), half(hour)),
        }
    }

    /// An hour on a chart's axis, where room is short: `06`, or `6 AM`.
    pub fn axis_hour(self, hour: u32) -> String {
        match self {
            Self::H24 => format!("{hour:02}"),
            Self::H12 => self.hour(hour),
        }
    }

    /// A log line's instant on the local clock, to the millisecond:
    /// `2026-10-04 07:20:00.250`, or `2026-10-04  7:20:00.250 AM`, the
    /// hour padded so lines stay aligned.
    pub fn log_stamp(self, at: Timestamp) -> String {
        let local = at + at.local_offset();
        let (year, month, day) = local.date(crate::time::SignedDuration::ZERO);
        let (hour, minute) = local.time_of_day(crate::time::SignedDuration::ZERO);
        let second = local.as_second().rem_euclid(60);
        let millis = local.as_millisecond().rem_euclid(1_000);
        let date = format!("{year:04}-{month:02}-{day:02}");
        match self {
            Self::H24 => format!("{date} {hour:02}:{minute:02}:{second:02}.{millis:03}"),
            Self::H12 => format!(
                "{date} {:>2}:{minute:02}:{second:02}.{millis:03} {}",
                twelve(hour),
                half(hour)
            ),
        }
    }

    /// A log line as written (`2026-10-04T07:20:00.250Z INFO …`) with its
    /// UTC instant on the local clock; other lines as they are.
    pub fn log_line(self, line: &str) -> String {
        let Some((stamp, rest)) = line.split_once(' ') else {
            return line.to_owned();
        };
        match stamp.parse::<Timestamp>() {
            Ok(at) if stamp.ends_with('Z') => format!("{} {rest}", self.log_stamp(at)),
            _ => line.to_owned(),
        }
    }

    /// The most columns [`Clock::hm`] takes.
    pub const fn hm_width(self) -> usize {
        match self {
            Self::H24 => 5,
            Self::H12 => 8,
        }
    }

    /// The most columns [`Clock::hms`] takes.
    pub const fn hms_width(self) -> usize {
        match self {
            Self::H24 => 8,
            Self::H12 => 11,
        }
    }
}

/// The hour on a 12-hour dial: 12 for midnight and noon.
fn twelve(hour: u32) -> u32 {
    match hour % 12 {
        0 => 12,
        h => h,
    }
}

fn half(hour: u32) -> &'static str {
    if hour < 12 { "AM" } else { "PM" }
}

/// Windows' own setting for the user: its time format (`h:mm:ss tt`, or
/// `HH:mm:ss`) has a lowercase `h` outside quotes for 12 hours.
#[cfg(windows)]
#[allow(unsafe_code)]
fn windows_clock() -> Option<Clock> {
    use windows_sys::Win32::Globalization::{GetLocaleInfoEx, LOCALE_STIMEFORMAT};
    let mut buf = [0u16; 80];
    // SAFETY: a null name is the user's default locale, and the buffer's
    // length is given, so at most that many units are written.
    let len = unsafe {
        GetLocaleInfoEx(
            std::ptr::null(),
            LOCALE_STIMEFORMAT,
            buf.as_mut_ptr(),
            buf.len() as i32,
        )
    };
    let len = usize::try_from(len).ok().filter(|&n| n > 0)?;
    let format = String::from_utf16_lossy(&buf[..len - 1]);
    Some(windows_format(&format))
}

#[cfg(any(windows, test))]
fn windows_format(format: &str) -> Clock {
    let mut quoted = false;
    for c in format.chars() {
        match c {
            '\'' => quoted = !quoted,
            'h' if !quoted => return Clock::H12,
            _ => {}
        }
    }
    Clock::H24
}

/// The glibc locales whose time format CLDR writes in 12 hours, sorted.
const TWELVE_HOURS: &[&str] = &[
    "aa_DJ", "aa_ER", "aa_ET", "agr_PE", "ak_GH", "am_ET", "an_ES", "anp_IN", "ar_AE", "ar_BH",
    "ar_DZ", "ar_EG", "ar_IN", "ar_IQ", "ar_JO", "ar_KW", "ar_LB", "ar_LY", "ar_OM", "ar_QA",
    "ar_SA", "ar_SD", "ar_SS", "ar_SY", "ar_TN", "ar_YE", "as_IN", "ayc_PE", "bem_ZM", "ber_DZ",
    "ber_MA", "bhb_IN", "bho_IN", "bho_NP", "bi_VU", "bn_BD", "bn_IN", "bo_IN", "brx_IN", "byn_ER",
    "chr_US", "ckb_IQ", "cmn_TW", "crh_UA", "csb_PL", "doi_IN", "dv_MV", "dz_BT", "el_CY", "el_GR",
    "en_AG", "en_AU", "en_CA", "en_HK", "en_IN", "en_NZ", "en_PH", "en_SG", "en_US", "en_ZM",
    "es_AR", "es_BO", "es_CL", "es_CO", "es_CR", "es_CU", "es_DO", "es_EC", "es_GT", "es_HN",
    "es_MX", "es_NI", "es_PA", "es_PE", "es_PR", "es_PY", "es_SV", "es_US", "es_UY", "es_VE",
    "fil_PH", "gez_ER", "gez_ET", "gu_IN", "hak_TW", "hi_IN", "hif_FJ", "hne_IN", "ht_HT", "ik_CA",
    "iu_CA", "kab_DZ", "km_KH", "kn_IN", "ko_KR", "kok_IN", "ks_IN", "li_BE", "li_NL", "lzh_TW",
    "mag_IN", "mai_IN", "mai_NP", "mhr_RU", "mi_NZ", "miq_NI", "mjw_IN", "ml_IN", "mni_IN",
    "mnw_MM", "mr_IN", "ms_MY", "nan_TW", "nhn_MX", "niu_NU", "niu_NZ", "nr_ZA", "om_ET", "or_IN",
    "pa_IN", "pa_PK", "pap_AW", "pap_CW", "quz_PE", "raj_IN", "sa_IN", "sat_IN", "sd_IN", "sgs_LT",
    "shs_CA", "sid_ET", "sm_WS", "so_DJ", "so_ET", "so_SO", "sq_AL", "ss_ZA", "ta_IN", "tcy_IN",
    "te_IN", "the_NP", "ti_ER", "ti_ET", "tig_ER", "tl_PH", "to_TO", "tpi_PG", "tr_CY", "ts_ZA",
    "unm_US", "ur_IN", "ur_PK", "ve_ZA", "wa_BE", "wal_ET", "yue_HK", "yuw_PG", "zh_HK", "zh_SG",
    "zh_TW",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_locale_decides_the_clock() {
        assert!(TWELVE_HOURS.is_sorted());
        for twelve in [
            "en_US.UTF-8",
            "en_US",
            "en_CA.utf8",
            "es_MX.UTF-8",
            "ko_KR.eucKR",
        ] {
            assert_eq!(Clock::of_locale(twelve), Clock::H12, "{twelve}");
        }
        for day in [
            "C.UTF-8",
            "POSIX",
            "C",
            "en_GB.UTF-8",
            "fr_CA.UTF-8",
            "de_DE@euro",
            "en",
            "",
        ] {
            assert_eq!(Clock::of_locale(day), Clock::H24, "{day}");
        }
    }

    #[test]
    fn times_read_on_either_dial() {
        let (h12, h24) = (Clock::H12, Clock::H24);
        assert_eq!(h24.hm(14, 5), "14:05");
        assert_eq!(h12.hm(14, 5), "2:05 PM");
        assert_eq!(h12.hm(0, 30), "12:30 AM");
        assert_eq!(h12.hm(12, 0), "12:00 PM");
        assert_eq!(h12.hms(23, 59, 9), "11:59:09 PM");
        assert_eq!(h24.hms(9, 5, 1), "09:05:01");
        assert_eq!(h24.hour(9), "09:00");
        assert_eq!(h12.hour(9), "9 AM");
        assert_eq!(h12.hour(0), "12 AM");
        assert_eq!(h24.axis_hour(6), "06");
        assert_eq!(h12.axis_hour(18), "6 PM");
        assert_eq!(h12.hm(23, 59).len(), h12.hm_width());
        assert_eq!(h12.hms(23, 59, 59).len(), h12.hms_width());
        assert_eq!(h24.hms(23, 59, 59).len(), h24.hms_width());
    }

    #[test]
    fn log_lines_read_on_the_local_clock() {
        // Whatever this machine's zone, the line moves by its offset.
        let at: Timestamp = "2026-10-04T07:20:00.250Z".parse().unwrap();
        let local = at + at.local_offset();
        let (h, m) = local.time_of_day(crate::time::SignedDuration::ZERO);
        let line = Clock::H24.log_line("2026-10-04T07:20:00.250Z INFO  ready");
        assert!(
            line.ends_with(&format!("{h:02}:{m:02}:00.250 INFO  ready")),
            "{line}"
        );
        assert_eq!(Clock::H24.log_line("not a stamp"), "not a stamp");
        assert_eq!(Clock::H24.log_line("  indented more"), "  indented more");
        if at.local_offset() == crate::time::SignedDuration::ZERO {
            assert_eq!(Clock::H12.log_stamp(at), "2026-10-04  7:20:00.250 AM");
            assert_eq!(Clock::H24.log_stamp(at), "2026-10-04 07:20:00.250");
        }
    }

    #[test]
    fn windows_formats_with_a_lowercase_h_are_12_hours() {
        assert_eq!(windows_format("h:mm:ss tt"), Clock::H12);
        assert_eq!(windows_format("tt hh:mm:ss"), Clock::H12);
        assert_eq!(windows_format("HH:mm:ss"), Clock::H24);
        assert_eq!(windows_format("HH' h 'mm"), Clock::H24);
    }
}
