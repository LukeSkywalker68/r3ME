//! The countries tv-logos has a folder for: what stands for each before the names of its channels, and the time it keeps.

/// Where channels are from.
#[derive(Debug)]
pub(crate) struct Country {
    /// Its folder, by which it is also set.
    pub(crate) folder: &'static str,
    pub(crate) name: &'static str,
    /// What stands for it before the name of a channel: "US: HBO".
    pub(crate) codes: &'static [&'static str],
    /// The folders of who shares its channels, and of its part of the world.
    pub(crate) around: &'static [&'static str],
}

impl Country {
    /// Whether these words are what stands for it: its name, or one of its codes, maybe with a kind of channel or how sharp it is,
    /// as in "US SPORTS". The "CH 5" of a channel is none.
    pub(crate) fn is_said_by(&self, words: &str) -> bool {
        let words = words.trim();
        let mut each = words.split(|c: char| !c.is_alphanumeric());
        let first = each.next().unwrap_or_default();
        let has_number = each.any(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_digit()));
        self.name.eq_ignore_ascii_case(words) || words.len() <= 12 && !has_number && !words.contains(['(', '[']) && self.has_code(first)
    }

    fn has_code(&self, word: &str) -> bool {
        self.codes.iter().any(|code| code.eq_ignore_ascii_case(word))
    }
}

/// The country whose code this is, written as codes are.
pub(crate) fn of_code(word: &str) -> Option<&'static Country> {
    COUNTRIES.iter().find(|c| c.codes.contains(&word))
}

impl Country {
    /// Where its channels are looked for: in its own folder, then around it, then among those seen everywhere.
    pub(crate) fn folders(&self) -> impl Iterator<Item = &'static str> {
        let own = self.folder;
        std::iter::once(own).chain(self.around.iter().copied()).chain((own != EVERYWHERE).then_some(EVERYWHERE))
    }
}

const fn country(folder: &'static str, name: &'static str, codes: &'static [&'static str], around: &'static [&'static str]) -> Country {
    Country { folder, name, codes, around }
}

pub(crate) const EUROPE: &str = "world-europe";
pub(crate) const ASIA: &str = "world-asia";
const LATIN_AMERICA: &str = "world-latin-america";
const MIDDLE_EAST: &str = "world-middle-east";
const AFRICA: &str = "world-africa";
pub(crate) const EVERYWHERE: &str = "international";

pub(crate) const COUNTRIES: &[Country] = &[
    country(AFRICA, "Africa", &["AFR"], &[]),
    country("albania", "Albania", &["AL", "ALB"], &[EUROPE]),
    // In lists of channels AR is Arabic.
    country("argentina", "Argentina", &["ARG"], &[LATIN_AMERICA]),
    country("australia", "Australia", &["AU", "AUS"], &[]),
    country("austria", "Austria", &["AT", "AUT"], &["germany", EUROPE]),
    country("azerbaijan", "Azerbaijan", &["AZ", "AZE"], &[]),
    country("belgium", "Belgium", &["BE", "BEL"], &[EUROPE]),
    country("brazil", "Brazil", &["BR", "BRA"], &[LATIN_AMERICA]),
    country("bulgaria", "Bulgaria", &["BG", "BUL"], &[EUROPE]),
    country("canada", "Canada", &["CA", "CAN"], &["united-states"]),
    country("caribbean", "Caribbean", &["CAR", "CARIB"], &[LATIN_AMERICA]),
    country("chile", "Chile", &["CL", "CHL"], &[LATIN_AMERICA]),
    country("costa-rica", "Costa Rica", &["CR", "CRC"], &[LATIN_AMERICA]),
    country("croatia", "Croatia", &["HR", "CRO"], &[EUROPE]),
    country("czech-republic", "Czechia", &["CZ", "CZE"], &[EUROPE]),
    country("nordic/denmark", "Denmark", &["DK", "DEN"], &[EUROPE]),
    country("nordic/finland", "Finland", &["FI", "FIN"], &[EUROPE]),
    country("france", "France", &["FR", "FRA"], &[EUROPE]),
    country("germany", "Germany", &["DE", "GER"], &[EUROPE]),
    country("greece", "Greece", &["GR", "GRE"], &[EUROPE]),
    country("hong-kong", "Hong Kong", &["HK"], &[ASIA]),
    country("hungary", "Hungary", &["HU", "HUN"], &[EUROPE]),
    country("nordic/iceland", "Iceland", &["IS", "ISL"], &[EUROPE]),
    country("india", "India", &["IN", "IND"], &[ASIA]),
    country("indonesia", "Indonesia", &["ID", "INDO"], &[ASIA, "malaysia", "singapore"]),
    country(EVERYWHERE, "International", &["INT", "INTL"], &[]),
    country("ireland", "Ireland", &["IE", "IRL"], &["united-kingdom"]),
    country("israel", "Israel", &["IL", "ISR"], &[]),
    country("italy", "Italy", &["IT", "ITA"], &[EUROPE]),
    country(LATIN_AMERICA, "Latin America", &["LA", "LAT", "LATAM", "LATINO", "CO", "COL", "PE", "PER", "VE", "VEN", "EC", "ECU", "BO", "PY", "UY", "URU", "PA", "PAN", "GT", "SV", "HN", "NI", "DO", "DOM", "PR", "CU"], &[]),
    country("lebanon", "Lebanon", &["LB", "LEB"], &[MIDDLE_EAST, "united-arab-emirates"]),
    country("lithuania", "Lithuania", &["LT", "LTU"], &[EUROPE]),
    country("luxembourg", "Luxembourg", &["LU", "LUX"], &[EUROPE]),
    country("malaysia", "Malaysia", &["MY", "MYS"], &["singapore", ASIA]),
    country("malta", "Malta", &["MT", "MLT"], &[EUROPE]),
    country("mexico", "Mexico", &["MX", "MEX"], &[LATIN_AMERICA]),
    country(MIDDLE_EAST, "Middle East", &["AR", "ARAB", "ARABIC", "MENA", "KSA", "QA", "KW", "BH", "OM", "JO", "IQ", "SY", "EG", "EGY"], &["united-arab-emirates", "lebanon"]),
    country("netherlands", "Netherlands", &["NL", "NED"], &[EUROPE]),
    country("new-zealand", "New Zealand", &["NZ", "NZL"], &["australia"]),
    country("nordic/norway", "Norway", &["NO", "NOR"], &[EUROPE]),
    country("philippines", "Philippines", &["PH", "PHI", "PHL", "PINOY"], &[ASIA, "malaysia", "singapore", "hong-kong"]),
    country("poland", "Poland", &["PL", "POL"], &[EUROPE]),
    country("portugal", "Portugal", &["PT", "POR"], &[EUROPE]),
    country("romania", "Romania", &["RO", "ROM", "ROU"], &[EUROPE]),
    country("russia", "Russia", &["RU", "RUS"], &[]),
    country("serbia", "Serbia", &["RS", "SRB", "SER"], &[EUROPE]),
    country("singapore", "Singapore", &["SG", "SGP"], &["malaysia", ASIA]),
    country("slovakia", "Slovakia", &["SK", "SVK"], &[EUROPE]),
    country("slovenia", "Slovenia", &["SI", "SLO"], &[EUROPE]),
    country("south-africa", "South Africa", &["ZA", "RSA"], &[AFRICA]),
    country("spain", "Spain", &["ES", "ESP"], &[EUROPE]),
    country("nordic/sweden", "Sweden", &["SE", "SWE"], &[EUROPE]),
    country("switzerland", "Switzerland", &["CH", "SUI"], &["germany", "france", "italy", EUROPE]),
    country("turkey", "Turkey", &["TR", "TUR"], &[]),
    country("ukraine", "Ukraine", &["UA", "UKR"], &[]),
    country("united-arab-emirates", "United Arab Emirates", &["AE", "UAE"], &[MIDDLE_EAST, "lebanon"]),
    country("united-kingdom", "United Kingdom", &["UK", "GB", "GBR"], &[]),
    country("united-states", "United States", &["US", "USA"], &[]),
];

/// The zones of time these countries keep, or what all of them begin with (`Australia/`). The first that fits counts.
const ZONES: &[(&str, &[&str])] = &[
    ("albania", &["Europe/Tirane"]),
    ("argentina", &["America/Argentina/", "America/Buenos_Aires"]),
    ("australia", &["Australia/"]),
    ("austria", &["Europe/Vienna"]),
    ("azerbaijan", &["Asia/Baku"]),
    ("belgium", &["Europe/Brussels"]),
    (
        "brazil",
        &[
            "America/Sao_Paulo", "America/Manaus", "America/Bahia", "America/Fortaleza", "America/Recife", "America/Belem", "America/Cuiaba", "America/Campo_Grande", "America/Maceio", "America/Porto_Velho", "America/Rio_Branco",
            "America/Boa_Vista", "America/Araguaina", "America/Santarem", "America/Noronha", "Brazil/",
        ],
    ),
    ("bulgaria", &["Europe/Sofia"]),
    (
        "canada",
        &[
            "America/Toronto", "America/Vancouver", "America/Edmonton", "America/Winnipeg", "America/Halifax", "America/Regina", "America/St_Johns", "America/Montreal", "America/Moncton", "America/Whitehorse", "America/Yellowknife",
            "America/Iqaluit", "Canada/",
        ],
    ),
    ("caribbean", &["America/Jamaica", "America/Barbados", "America/Port_of_Spain", "America/Nassau", "America/Curacao", "America/Martinique", "America/Guadeloupe"]),
    ("chile", &["America/Santiago", "America/Punta_Arenas"]),
    ("costa-rica", &["America/Costa_Rica"]),
    ("croatia", &["Europe/Zagreb"]),
    ("czech-republic", &["Europe/Prague"]),
    ("nordic/denmark", &["Europe/Copenhagen"]),
    ("nordic/finland", &["Europe/Helsinki"]),
    ("france", &["Europe/Paris"]),
    ("germany", &["Europe/Berlin"]),
    ("greece", &["Europe/Athens"]),
    ("hong-kong", &["Asia/Hong_Kong"]),
    ("hungary", &["Europe/Budapest"]),
    ("nordic/iceland", &["Atlantic/Reykjavik"]),
    ("india", &["Asia/Kolkata", "Asia/Calcutta"]),
    ("indonesia", &["Asia/Jakarta", "Asia/Makassar", "Asia/Jayapura", "Asia/Pontianak"]),
    ("ireland", &["Europe/Dublin"]),
    ("israel", &["Asia/Jerusalem", "Asia/Tel_Aviv"]),
    ("italy", &["Europe/Rome"]),
    ("lebanon", &["Asia/Beirut"]),
    ("lithuania", &["Europe/Vilnius"]),
    ("luxembourg", &["Europe/Luxembourg"]),
    ("malaysia", &["Asia/Kuala_Lumpur", "Asia/Kuching"]),
    ("malta", &["Europe/Malta"]),
    (
        "mexico",
        &[
            "America/Mexico_City", "America/Monterrey", "America/Tijuana", "America/Cancun", "America/Merida", "America/Chihuahua", "America/Ciudad_Juarez", "America/Hermosillo", "America/Mazatlan", "America/Matamoros",
            "America/Bahia_Banderas", "Mexico/",
        ],
    ),
    ("netherlands", &["Europe/Amsterdam"]),
    ("new-zealand", &["Pacific/Auckland"]),
    ("nordic/norway", &["Europe/Oslo"]),
    ("philippines", &["Asia/Manila"]),
    ("poland", &["Europe/Warsaw"]),
    ("portugal", &["Europe/Lisbon", "Atlantic/Madeira", "Atlantic/Azores"]),
    ("romania", &["Europe/Bucharest"]),
    ("russia", &["Europe/Moscow", "Europe/Kaliningrad", "Europe/Samara", "Europe/Volgograd", "Asia/Yekaterinburg", "Asia/Omsk", "Asia/Novosibirsk", "Asia/Krasnoyarsk", "Asia/Irkutsk", "Asia/Yakutsk", "Asia/Vladivostok"]),
    ("serbia", &["Europe/Belgrade"]),
    ("singapore", &["Asia/Singapore"]),
    ("slovakia", &["Europe/Bratislava"]),
    ("slovenia", &["Europe/Ljubljana"]),
    ("south-africa", &["Africa/Johannesburg"]),
    ("spain", &["Europe/Madrid", "Atlantic/Canary", "Africa/Ceuta"]),
    ("nordic/sweden", &["Europe/Stockholm"]),
    ("switzerland", &["Europe/Zurich"]),
    ("turkey", &["Europe/Istanbul"]),
    ("ukraine", &["Europe/Kyiv", "Europe/Kiev"]),
    ("united-arab-emirates", &["Asia/Dubai"]),
    ("united-kingdom", &["Europe/London", "Europe/Belfast"]),
    (
        "united-states",
        &[
            "America/New_York", "America/Chicago", "America/Denver", "America/Los_Angeles", "America/Phoenix", "America/Detroit", "America/Boise", "America/Anchorage", "America/Juneau", "America/Indiana/", "America/Indianapolis",
            "America/Kentucky/", "America/Louisville", "America/North_Dakota/", "America/Menominee", "Pacific/Honolulu", "US/",
        ],
    ),
    (
        LATIN_AMERICA,
        &[
            "America/Bogota", "America/Lima", "America/Caracas", "America/Guayaquil", "America/La_Paz", "America/Asuncion", "America/Montevideo", "America/Panama", "America/Guatemala", "America/El_Salvador", "America/Tegucigalpa",
            "America/Managua", "America/Santo_Domingo", "America/Puerto_Rico", "America/Havana",
        ],
    ),
    (MIDDLE_EAST, &["Asia/Riyadh", "Asia/Qatar", "Asia/Kuwait", "Asia/Bahrain", "Asia/Muscat", "Asia/Amman", "Asia/Baghdad", "Asia/Damascus", "Africa/Cairo"]),
    (AFRICA, &["Africa/"]),
];

/// The country that keeps this time, `Asia/Manila`.
pub(crate) fn of_zone(zone: &str) -> Option<&'static Country> {
    let fits = |z: &str| z == zone || z.ends_with('/') && zone.starts_with(z);
    let folder = ZONES.iter().find(|(_, zones)| zones.iter().any(|z| fits(z)))?.0;
    COUNTRIES.iter().find(|c| c.folder == folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_country_is_there_once() {
        let mut codes: Vec<_> = COUNTRIES.iter().flat_map(|c| c.codes).collect();
        let all = codes.len();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), all);
        let is_known = |folder: &&str| [EUROPE, ASIA].contains(folder) || COUNTRIES.iter().any(|o| o.folder == *folder);
        assert!(COUNTRIES.iter().all(|c| c.around.iter().all(|f| is_known(f) && *f != c.folder && *f != EVERYWHERE)));
        assert!(COUNTRIES.iter().map(|c| c.name).is_sorted());
    }

    #[test]
    fn a_zone_says_the_country() {
        let of = |zone| of_zone(zone).map(|c| c.name);
        for (zone, name) in [("Asia/Manila", "Philippines"), ("America/Indiana/Knox", "United States"), ("America/Bahia_Banderas", "Mexico"), ("Africa/Johannesburg", "South Africa"), ("Africa/Lagos", "Africa")] {
            assert_eq!(of(zone), Some(name), "{zone}");
        }
        assert_eq!((of("UTC"), of("")), (None, None));
        assert!(ZONES.iter().all(|(folder, zones)| !zones.is_empty() && COUNTRIES.iter().any(|c| c.folder == *folder)));
    }
}
