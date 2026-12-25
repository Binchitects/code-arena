//! Which country a person is in, as their time zone tells, where winter brings snow, and the days a country mourns.

use super::tables::{HIJRI, JUMADA_II, MUHARRAM, RABI_I, RAMADAN, SAFAR, SHAWWAL, in_iran, umm_al_qura};
use super::{Day, Where, day::number};

/// Where the person is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Country {
    /// A country the scenes know something of, by its two letters.
    Known(&'static str),
    /// Some other country: it has the days of everywhere, and no snow of its own accord.
    Other,
    /// Nobody knows (a server's clock, a time zone of no place).
    Unknown,
}

impl Country {
    /// A country's two letters, in any case.
    fn named(letters: &str) -> Option<Country> {
        let fits = letters.len() == 2 && letters.bytes().all(|b| b.is_ascii_alphabetic());
        fits.then(|| {
            let known = ZONES.iter().find(|(c, _)| c.eq_ignore_ascii_case(letters));
            known.map_or(Country::Other, |(c, _)| Country::Known(c))
        })
    }

    pub(super) fn is(self, any_of: &[&str]) -> bool {
        matches!(self, Country::Known(c) if any_of.contains(&c))
    }
}

/// The parts of a time zone's name that say a place on the earth.
const AREAS: &[&str] = &[
    "Africa",
    "America",
    "Antarctica",
    "Arctic",
    "Asia",
    "Atlantic",
    "Australia",
    "Brazil",
    "Europe",
    "Indian",
    "Mexico",
    "Pacific",
];

/// The country of a time zone's name.
fn of_zone(zone: &str) -> Country {
    let zone = zone.trim();
    if zone.is_empty() {
        return Country::Unknown;
    }
    if let Some((c, _)) = ZONES.iter().find(|(_, zones)| zones.split_whitespace().any(|z| z == zone)) {
        return Country::Known(c);
    }
    let area = zone.split_once('/').map(|(area, _)| area);
    if area.is_some_and(|a| AREAS.contains(&a)) { Country::Other } else { Country::Unknown }
}

/// A language's own two or three letters and the country named after them (`fa-IR`, `fa_IR.UTF-8`, `zh-Hans-CN`).
pub(super) fn language(tag: &str) -> (String, Option<&str>) {
    let tag = tag.trim().split(['.', '@']).next().unwrap_or("");
    let mut parts = tag.split(['-', '_']);
    let own = parts.next().unwrap_or("").to_ascii_lowercase();
    (own, parts.find(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_alphabetic())))
}

/// The person's country: the one they set by hand, else their time zone's, else the one their system says, else the
/// one their first language names. American English names none: it is what a computer speaks before it is asked.
pub(super) fn country(by_hand: &str, at: &Where) -> Country {
    if let Some(set) = Country::named(by_hand.trim()) {
        return set;
    }
    match of_zone(&at.zone) {
        Country::Unknown => {}
        found => return found,
    }
    if let Some(said) = Country::named(at.country.trim()) {
        return said;
    }
    let named = at.languages.first().and_then(|tag| {
        let (own, country) = language(tag);
        country.filter(|c| !(own == "en" && c.eq_ignore_ascii_case("US")))
    });
    named.and_then(Country::named).unwrap_or(Country::Unknown)
}

/// Countries north of the equator with snow in some part of them in most winters.
const SNOW_NORTH: &[&str] = &[
    "AD", "AF", "AL", "AM", "AT", "AX", "AZ", "BA", "BE", "BG", "BY", "CA", "CH", "CN", "CZ", "DE", "DK", "EE", "ES",
    "FI", "FO", "FR", "GB", "GE", "GG", "GL", "GR", "HR", "HU", "IE", "IM", "IR", "IS", "IT", "JE", "JP", "KG", "KP",
    "KR", "KZ", "LI", "LT", "LU", "LV", "MD", "ME", "MK", "MN", "NL", "NO", "PL", "PM", "RO", "RS", "RU", "SE", "SI",
    "SJ", "SK", "SM", "TJ", "TR", "UA", "US", "UZ", "VA",
];
/// And south of it, where winter is June to August.
const SNOW_SOUTH: &[&str] = &["AR", "AU", "CL", "LS", "NZ", "ZA"];

/// The month a winter with snow begins in: December, June, or none here. Where the country is not known: December.
pub(super) fn winter(country: Country) -> Option<u8> {
    if country == Country::Unknown || country.is(SNOW_NORTH) {
        return Some(12);
    }
    country.is(SNOW_SOUTH).then_some(6)
}

/// How a country keeps a day of mourning.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Quiet {
    /// A picture may stand there, with no play in it.
    Still,
    /// Nothing is shown.
    Nothing,
}

/// The countries that keep the great days of Muharram, Safar and Ramadan as days of mourning.
const MOURNS: &[&str] = &["BH", "IQ", "IR", "LB"];

/// Whether `day` is one of mourning in `country`. Only days that come every year are known here: there is no network,
/// so a mourning that a country declares is not. The person says that themselves ("Not Until I Say").
pub(super) fn quiet(day: i32, country: Country) -> Option<Quiet> {
    if country.is(&["CN"]) {
        // The days of the dead in spring, and the memorial day of December.
        let year = Day::of_number(day).year;
        let days = [(number(year, 4, 4), number(year, 4, 6)), (number(year, 12, 13), number(year, 12, 13))];
        return days.iter().any(|(from, to)| (*from..=*to).contains(&day)).then_some(Quiet::Nothing);
    }
    if !country.is(MOURNS) {
        return None;
    }
    let iran = country.is(&["IR"]);
    HIJRI.filter_map(|year| in_year(day, year, iran)).max()
}

/// The mourning of one Islamic year on `day`.
fn in_year(day: i32, year: i32, iran: bool) -> Option<Quiet> {
    // A month's first day, and how many days later it may be: as printed in Iran, else as expected, where the moon may
    // be seen a day later or two.
    let month = |month: u8| {
        let printed = if iran { in_iran(year, month) } else { None };
        printed.or_else(|| umm_al_qura(year, month).map(|d| (d, 2)))
    };
    let within =
        |(first, late): (i32, i32), from: i32, to: i32| (first + from - 1..=first + to - 1 + late).contains(&day);
    // The ninth of Muharram to the day after the tenth, the fortieth day after it, the nights of Ramadan from the
    // nineteenth to the twenty-third, and the end of Safar.
    let great = [(MUHARRAM, 9, 11), (SAFAR, 20, 20), (RAMADAN, 19, 23)];
    if great.iter().any(|(m, from, to)| month(*m).is_some_and(|m| within(m, *from, *to))) {
        return Some(Quiet::Nothing);
    }
    if let (Some(safar), Some((next, late))) = (month(SAFAR), month(RABI_I))
        && (safar.0 + 27..next + late).contains(&day)
    {
        return Some(Quiet::Nothing);
    }
    // Smaller ones, kept in Iran.
    let small = [(RABI_I, 8), (SHAWWAL, 25), (JUMADA_II, 3)];
    let small = small.iter().any(|(m, d)| month(*m).is_some_and(|(first, late)| within((first, late.min(1)), *d, *d)));
    (iran && small).then_some(Quiet::Still)
}

/// The time zones of the countries the scenes know, old names too (`Asia/Saigon`, `PRC`): by country. From the system's
/// `zone.tab` and the links of tzdata 2026. A zone of another country is known to be elsewhere by its area alone.
const ZONES: &[(&str, &str)] = &[
    ("AD", "Europe/Andorra"),
    ("AF", "Asia/Kabul"),
    ("AL", "Europe/Tirane"),
    ("AM", "Asia/Yerevan"),
    (
        "AR",
        "America/Argentina/Buenos_Aires America/Argentina/Catamarca America/Argentina/ComodRivadavia \
         America/Argentina/Cordoba America/Argentina/Jujuy America/Argentina/La_Rioja America/Argentina/Mendoza \
         America/Argentina/Rio_Gallegos America/Argentina/Salta America/Argentina/San_Juan \
         America/Argentina/San_Luis America/Argentina/Tucuman America/Argentina/Ushuaia America/Buenos_Aires \
         America/Catamarca America/Cordoba America/Jujuy America/Mendoza America/Rosario",
    ),
    ("AT", "Europe/Vienna"),
    (
        "AU",
        "Antarctica/Macquarie Australia/ACT Australia/Adelaide Australia/Brisbane Australia/Broken_Hill \
         Australia/Canberra Australia/Currie Australia/Darwin Australia/Eucla Australia/Hobart Australia/LHI \
         Australia/Lindeman Australia/Lord_Howe Australia/Melbourne Australia/NSW Australia/North Australia/Perth \
         Australia/Queensland Australia/South Australia/Sydney Australia/Tasmania Australia/Victoria \
         Australia/West Australia/Yancowinna",
    ),
    ("AX", "Europe/Mariehamn"),
    ("AZ", "Asia/Baku"),
    ("BA", "Europe/Sarajevo"),
    ("BE", "Europe/Brussels"),
    ("BG", "Europe/Sofia"),
    ("BH", "Asia/Bahrain"),
    ("BY", "Europe/Minsk"),
    (
        "CA",
        "America/Atikokan America/Blanc-Sablon America/Cambridge_Bay America/Coral_Harbour America/Creston \
         America/Dawson America/Dawson_Creek America/Edmonton America/Fort_Nelson America/Glace_Bay \
         America/Goose_Bay America/Halifax America/Inuvik America/Iqaluit America/Moncton America/Montreal \
         America/Nipigon America/Pangnirtung America/Rainy_River America/Rankin_Inlet America/Regina \
         America/Resolute America/St_Johns America/Swift_Current America/Thunder_Bay America/Toronto \
         America/Vancouver America/Whitehorse America/Winnipeg America/Yellowknife Canada/Atlantic Canada/Central \
         Canada/Eastern Canada/Mountain Canada/Newfoundland Canada/Pacific Canada/Saskatchewan Canada/Yukon",
    ),
    ("CH", "Europe/Zurich"),
    (
        "CL",
        "America/Coyhaique America/Punta_Arenas America/Santiago Chile/Continental Chile/EasterIsland \
         Pacific/Easter",
    ),
    ("CN", "Asia/Chongqing Asia/Chungking Asia/Harbin Asia/Kashgar Asia/Shanghai Asia/Urumqi PRC"),
    ("CZ", "Europe/Prague"),
    ("DE", "Europe/Berlin Europe/Busingen"),
    ("DK", "Europe/Copenhagen"),
    ("EE", "Europe/Tallinn"),
    ("ES", "Africa/Ceuta Atlantic/Canary Europe/Madrid"),
    ("FI", "Europe/Helsinki"),
    ("FO", "Atlantic/Faeroe Atlantic/Faroe"),
    ("FR", "Europe/Paris"),
    ("GB", "Europe/Belfast Europe/London GB GB-Eire"),
    ("GE", "Asia/Tbilisi"),
    ("GG", "Europe/Guernsey"),
    ("GL", "America/Danmarkshavn America/Godthab America/Nuuk America/Scoresbysund America/Thule"),
    ("GR", "Europe/Athens"),
    ("HK", "Asia/Hong_Kong Hongkong"),
    ("HR", "Europe/Zagreb"),
    ("HU", "Europe/Budapest"),
    ("IE", "Eire Europe/Dublin"),
    ("IM", "Europe/Isle_of_Man"),
    ("IQ", "Asia/Baghdad"),
    ("IR", "Asia/Tehran Iran"),
    ("IS", "Atlantic/Reykjavik Iceland"),
    ("IT", "Europe/Rome"),
    ("JE", "Europe/Jersey"),
    ("JP", "Asia/Tokyo Japan"),
    ("KG", "Asia/Bishkek"),
    ("KP", "Asia/Pyongyang"),
    ("KR", "Asia/Seoul ROK"),
    ("KZ", "Asia/Almaty Asia/Aqtau Asia/Aqtobe Asia/Atyrau Asia/Oral Asia/Qostanay Asia/Qyzylorda"),
    ("LB", "Asia/Beirut"),
    ("LI", "Europe/Vaduz"),
    ("LS", "Africa/Maseru"),
    ("LT", "Europe/Vilnius"),
    ("LU", "Europe/Luxembourg"),
    ("LV", "Europe/Riga"),
    ("MD", "Europe/Chisinau Europe/Tiraspol"),
    ("ME", "Europe/Podgorica"),
    ("MK", "Europe/Skopje"),
    ("MN", "Asia/Choibalsan Asia/Hovd Asia/Ulaanbaatar Asia/Ulan_Bator"),
    ("MO", "Asia/Macao Asia/Macau"),
    ("MY", "Asia/Kuala_Lumpur Asia/Kuching"),
    ("NL", "Europe/Amsterdam"),
    ("NO", "Atlantic/Jan_Mayen Europe/Oslo"),
    ("NZ", "NZ NZ-CHAT Pacific/Auckland Pacific/Chatham"),
    ("PL", "Europe/Warsaw Poland"),
    ("PM", "America/Miquelon"),
    ("RO", "Europe/Bucharest"),
    ("RS", "Europe/Belgrade"),
    (
        "RU",
        "Asia/Anadyr Asia/Barnaul Asia/Chita Asia/Irkutsk Asia/Kamchatka Asia/Khandyga Asia/Krasnoyarsk \
         Asia/Magadan Asia/Novokuznetsk Asia/Novosibirsk Asia/Omsk Asia/Sakhalin Asia/Srednekolymsk Asia/Tomsk \
         Asia/Ust-Nera Asia/Vladivostok Asia/Yakutsk Asia/Yekaterinburg Europe/Astrakhan Europe/Kaliningrad \
         Europe/Kirov Europe/Moscow Europe/Samara Europe/Saratov Europe/Ulyanovsk Europe/Volgograd W-SU",
    ),
    ("SE", "Europe/Stockholm"),
    ("SG", "Asia/Singapore Singapore"),
    ("SI", "Europe/Ljubljana"),
    ("SJ", "Arctic/Longyearbyen"),
    ("SK", "Europe/Bratislava"),
    ("SM", "Europe/San_Marino"),
    ("TJ", "Asia/Dushanbe"),
    ("TM", "Asia/Ashgabat Asia/Ashkhabad"),
    ("TR", "Asia/Istanbul Europe/Istanbul Turkey"),
    ("TW", "Asia/Taipei ROC"),
    ("UA", "Europe/Kiev Europe/Kyiv Europe/Simferopol Europe/Uzhgorod Europe/Zaporozhye"),
    (
        "US",
        "America/Adak America/Anchorage America/Atka America/Boise America/Chicago America/Denver America/Detroit \
         America/Fort_Wayne America/Indiana/Indianapolis America/Indiana/Knox America/Indiana/Marengo \
         America/Indiana/Petersburg America/Indiana/Tell_City America/Indiana/Vevay America/Indiana/Vincennes \
         America/Indiana/Winamac America/Indianapolis America/Juneau America/Kentucky/Louisville \
         America/Kentucky/Monticello America/Knox_IN America/Los_Angeles America/Louisville America/Menominee \
         America/Metlakatla America/New_York America/Nome America/North_Dakota/Beulah America/North_Dakota/Center \
         America/North_Dakota/New_Salem America/Phoenix America/Shiprock America/Sitka America/Yakutat Navajo \
         Pacific/Honolulu Pacific/Johnston US/Alaska US/Aleutian US/Arizona US/Central US/East-Indiana US/Eastern \
         US/Hawaii US/Indiana-Starke US/Michigan US/Mountain US/Pacific",
    ),
    ("UZ", "Asia/Samarkand Asia/Tashkent"),
    ("VA", "Europe/Vatican"),
    ("VN", "Asia/Ho_Chi_Minh Asia/Saigon"),
    ("ZA", "Africa/Johannesburg"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn zone(name: &str) -> Country {
        country("", &Where { zone: name.into(), ..Where::default() })
    }

    #[test]
    fn a_time_zone_gives_its_country_by_its_old_name_too() {
        for (name, letters) in [
            ("Asia/Tehran", "IR"),
            ("Iran", "IR"),
            ("Asia/Saigon", "VN"),
            ("Asia/Ho_Chi_Minh", "VN"),
            ("PRC", "CN"),
            ("Asia/Urumqi", "CN"),
            ("ROK", "KR"),
            ("Hongkong", "HK"),
            ("Europe/Kiev", "UA"),
            ("Europe/Kyiv", "UA"),
            ("America/Argentina/Buenos_Aires", "AR"),
            ("America/Buenos_Aires", "AR"),
            ("America/New_York", "US"),
            ("NZ", "NZ"),
        ] {
            assert_eq!(zone(name), Country::Known(letters), "{name}");
        }
        for name in ["Africa/Lagos", "Asia/Dubai", "Asia/Kolkata", "Brazil/East", "Indian/Maldives"] {
            assert_eq!(zone(name), Country::Other, "{name}");
        }
        for name in ["", "UTC", "Etc/UTC", "Etc/GMT+3", "GMT", "Universal", "localtime", "Nowhere"] {
            assert_eq!(zone(name), Country::Unknown, "{name}");
        }
        // No zone is two countries', and the countries are in order.
        let mut all: Vec<&str> = ZONES.iter().flat_map(|(_, z)| z.split_whitespace()).collect();
        let many = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), many);
        assert!(ZONES.is_sorted_by_key(|(c, _)| *c));
        for known in SNOW_NORTH.iter().chain(SNOW_SOUTH).chain(MOURNS) {
            assert!(ZONES.iter().any(|(c, _)| c == known), "{known} has no zone");
        }
    }

    #[test]
    fn the_country_is_the_one_set_then_the_zone_s_then_the_system_s_then_the_language_s() {
        let mut at = Where { zone: "Europe/Berlin".into(), country: "FR".into(), languages: vec!["fa-IR".into()] };
        assert_eq!(country(" ir ", &at), Country::Known("IR"));
        assert_eq!(country("", &at), Country::Known("DE"));
        assert_eq!(country("Iran", &at), Country::Known("DE"), "not two letters");
        at.zone = "Etc/UTC".into();
        assert_eq!(country("", &at), Country::Known("FR"));
        at.country.clear();
        assert_eq!(country("", &at), Country::Known("IR"));
        at.languages = vec!["en_US.UTF-8".into(), "fa-IR".into()];
        assert_eq!(country("", &at), Country::Unknown, "a computer's own language is no place");
        at.languages = vec!["zh-Hans-CN".into()];
        assert_eq!(country("", &at), Country::Known("CN"));
        assert_eq!(country("BR", &at), Country::Other);
        assert_eq!(language("zh-Hans-CN"), ("zh".into(), Some("CN")));
        assert_eq!(language("fa_IR.UTF-8@x"), ("fa".into(), Some("IR")));
        assert_eq!(language("C"), ("c".into(), None));
    }

    /// The days of mourning of a country between two days, as text.
    fn days(letters: &'static str, from: (i32, u8, u8), to: (i32, u8, u8)) -> Vec<String> {
        (number(from.0, from.1, from.2)..=number(to.0, to.1, to.2))
            .filter_map(|d| {
                let how = quiet(d, Country::Known(letters))?;
                Some(format!("{}{}", Day::of_number(d), if how == Quiet::Still { " still" } else { "" }))
            })
            .collect()
    }

    #[test]
    fn in_iran_the_days_of_mourning_are_those_printed_there_and_later_ones_have_room() {
        let year = days("IR", (2026, 6, 1), (2027, 5, 31));
        assert_eq!(
            year,
            [
                "2026-06-24",
                "2026-06-25",
                "2026-06-26", // Tasua, Ashura and the day after
                "2026-08-04", // Arbaeen
                "2026-08-12",
                "2026-08-13",       // 28 Safar and its last day
                "2026-08-21 still", // 8 Rabi al-Awwal
                "2026-11-13 still", // 3 Jumada II
                "2027-02-26",
                "2027-02-27",
                "2027-02-28",
                "2027-03-01",
                "2027-03-02",       // 19 to 23 Ramadan
                "2027-04-03 still", // 25 Shawwal, the day after Sizdah Bedar and not on it
            ]
        );
        // Not printed yet: from Umm al-Qura's day to two days after it.
        assert_eq!(
            days("IR", (2028, 5, 20), (2028, 6, 20)),
            ["2028-06-02", "2028-06-03", "2028-06-04", "2028-06-05", "2028-06-06"]
        );
        // The Persian new year itself, seven years on.
        assert!(days("IR", (2035, 3, 19), (2035, 3, 23)).len() == 5);
        // The small days are Iran's; the great ones are kept in four countries.
        assert_eq!(days("IQ", (2026, 11, 1), (2026, 11, 30)), Vec::<String>::new());
        assert_eq!(days("LB", (2027, 6, 1), (2027, 6, 30)).len(), 5);
        assert_eq!(days("TR", (2026, 1, 1), (2030, 12, 31)), Vec::<String>::new());
        assert_eq!(days("CN", (2027, 1, 1), (2027, 12, 31)), ["2027-04-04", "2027-04-05", "2027-04-06", "2027-12-13"]);
    }
}
