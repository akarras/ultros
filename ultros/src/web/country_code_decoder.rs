use std::{convert::Infallible, fmt::Display};

use axum::{
    extract::OptionalFromRequestParts,
    http::{HeaderMap, HeaderName, request::Parts},
    response::IntoResponse,
};
use isocountry::CountryCode;

#[derive(Debug, Copy, Clone)]
pub(crate) enum Region {
    Japan,
    NorthAmerica,
    Europe,
    Oceania,
    China,
    Korea,
}

impl IntoResponse for Region {
    fn into_response(self) -> axum::response::Response {
        self.as_str().into_response()
    }
}

/// "CF-IPCountry"
static CFCOUNTRY_CODE: HeaderName = HeaderName::from_static("cf-ipcountry");

impl<S: Send + Sync> OptionalFromRequestParts<S> for Region {
    type Rejection = Infallible;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Option<Self>, Self::Rejection> {
        Ok(Self::from_headers(&parts.headers))
    }
}

impl Region {
    /// `None` without a country. Cloudflare also sends codes that name none: `XX`
    /// for an unknown address, `T1` for Tor and `EU` for unspecified Europe.
    pub(crate) fn from_headers(headers: &HeaderMap) -> Option<Self> {
        let country = headers.get(&CFCOUNTRY_CODE)?.to_str().ok()?;
        CountryCode::for_alpha2_caseless(country)
            .ok()
            .map(Self::from)
    }

    fn as_str(&self) -> &'static str {
        match self {
            Region::Japan => "Japan",
            Region::NorthAmerica => "North-America",
            Region::Europe => "Europe",
            Region::Oceania => "Oceania",
            Region::China => "中国",
            Region::Korea => "한국",
        }
    }
}

impl AsRef<str> for Region {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl Display for Region {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<CountryCode> for Region {
    fn from(value: CountryCode) -> Self {
        match value {
            CountryCode::USA | CountryCode::MEX | CountryCode::CAN => Region::NorthAmerica,
            CountryCode::JPN => Region::Japan,
            CountryCode::KOR => Region::Korea,
            CountryCode::CHN => Region::China,
            CountryCode::AUS
            | CountryCode::NZL
            | CountryCode::FJI
            | CountryCode::GUM
            | CountryCode::WSM
            | CountryCode::PNG
            | CountryCode::TON
            | CountryCode::PLW
            | CountryCode::NCL
            | CountryCode::TUV => Region::Oceania,
            // I'm sort of assuming there's more
            _ => Region::Europe,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_region(country: CountryCode, expected: &str) {
        let r: Region = country.into();
        assert_eq!(r.as_str(), expected, "country {country:?}");
    }

    /// These codes used to answer every page with a 400.
    #[tokio::test]
    async fn codes_without_a_country_are_not_an_error() {
        for (country, expected) in [
            (Some("XX"), None),
            (Some("T1"), None),
            (Some("EU"), None),
            (None, None),
            (Some("jp"), Some("Japan")),
        ] {
            let mut request = axum::http::Request::builder();
            if let Some(country) = country {
                request = request.header(&CFCOUNTRY_CODE, country);
            }
            let (mut parts, ()) = request.body(()).unwrap().into_parts();
            let Ok(region) =
                <Region as OptionalFromRequestParts<()>>::from_request_parts(&mut parts, &()).await;
            assert_eq!(
                region.map(|r| r.to_string()).as_deref(),
                expected,
                "{country:?}"
            );
        }
    }

    #[test]
    fn north_america_countries_map_to_north_america() {
        for c in [CountryCode::USA, CountryCode::CAN, CountryCode::MEX] {
            assert_region(c, "North-America");
        }
    }

    #[test]
    fn japan_maps_to_japan() {
        assert_region(CountryCode::JPN, "Japan");
    }

    #[test]
    fn korea_maps_to_korea() {
        let r: Region = CountryCode::KOR.into();
        assert!(matches!(r, Region::Korea));
    }

    #[test]
    fn china_maps_to_china() {
        let r: Region = CountryCode::CHN.into();
        assert!(matches!(r, Region::China));
    }

    #[test]
    fn oceania_countries_map_to_oceania() {
        for c in [
            CountryCode::AUS,
            CountryCode::NZL,
            CountryCode::FJI,
            CountryCode::GUM,
            CountryCode::WSM,
            CountryCode::PNG,
            CountryCode::TON,
            CountryCode::PLW,
            CountryCode::NCL,
            CountryCode::TUV,
        ] {
            assert_region(c, "Oceania");
        }
    }

    #[test]
    fn unknown_country_defaults_to_europe() {
        // Pick a random European country and a few not handled above.
        for c in [
            CountryCode::DEU,
            CountryCode::FRA,
            CountryCode::GBR,
            CountryCode::IND, // India — not in any explicit branch
            CountryCode::BRA, // Brazil — falls into Europe via the catch-all (documented quirk)
        ] {
            assert_region(c, "Europe");
        }
    }

    #[test]
    fn display_renders_region_name() {
        assert_eq!(Region::Japan.to_string(), "Japan");
        assert_eq!(Region::NorthAmerica.to_string(), "North-America");
        assert_eq!(Region::Europe.to_string(), "Europe");
        assert_eq!(Region::Oceania.to_string(), "Oceania");
        // The Chinese and Korean display strings are localized.
        assert_eq!(Region::China.to_string(), "中国");
        assert_eq!(Region::Korea.to_string(), "한국");
    }

    #[test]
    fn as_ref_matches_as_str() {
        assert_eq!(AsRef::<str>::as_ref(&Region::NorthAmerica), "North-America");
    }
}
