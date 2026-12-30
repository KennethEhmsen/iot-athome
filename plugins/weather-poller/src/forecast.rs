//! Open-Meteo request and response, without any host calls.

use serde::Deserialize;

pub const DEFAULT_API_URL: &str = "https://api.open-meteo.com/v1/forecast";

/// Open-Meteo's name for a value → our entity name. The query asks for
/// metric units: °C, %, hPa, m/s, mm and %.
const VALUES: &[(&str, &str)] = &[
    ("temperature_2m", "temperature"),
    ("relative_humidity_2m", "humidity"),
    ("pressure_msl", "pressure"),
    ("wind_speed_10m", "wind_speed"),
    ("precipitation", "precipitation"),
    ("cloud_cover", "cloud_cover"),
];

#[derive(Debug, PartialEq)]
pub struct Location {
    pub latitude: f64,
    pub longitude: f64,
    /// Device token in the bus subject.
    pub name: String,
}

impl Location {
    /// Build from the plugin's settings; `Err` says what to fix.
    pub fn from_settings(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let coordinate = |key: &str, max: f64| {
            let raw = get(key).ok_or_else(|| format!("`{key}` is not set"))?;
            match raw.trim().parse::<f64>() {
                Ok(v) if v.abs() <= max => Ok(v),
                _ => Err(format!("`{key}` must be a number from -{max} to {max}")),
            }
        };
        let name = get("name").unwrap_or_else(|| "home".to_owned());
        let valid = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || "-_".contains(c);
        if name.is_empty() || !name.chars().all(valid) {
            return Err("`name` may only contain a-z, 0-9, `-` and `_`".to_owned());
        }
        Ok(Self {
            latitude: coordinate("latitude", 90.0)?,
            longitude: coordinate("longitude", 180.0)?,
            name,
        })
    }

    pub fn url(&self, api_url: &str) -> String {
        let current: Vec<&str> = VALUES.iter().map(|(theirs, _)| *theirs).collect();
        format!(
            "{api_url}?latitude={}&longitude={}&current={},is_day&wind_speed_unit=ms&timeformat=unixtime",
            self.latitude,
            self.longitude,
            current.join(","),
        )
    }
}

#[derive(Debug, PartialEq)]
pub struct Current {
    /// When the values apply, in Unix seconds.
    pub time: i64,
    /// Whether the sun is up.
    pub daylight: Option<bool>,
    /// `(entity, value)` for every value the answer had.
    pub values: Vec<(&'static str, f64)>,
}

/// Read the `current` block. A value that is missing or null is left out.
pub fn parse(body: &[u8]) -> Result<Current, String> {
    #[derive(Deserialize)]
    struct Response {
        current: Block,
    }
    #[derive(Deserialize)]
    struct Block {
        time: i64,
        #[serde(flatten)]
        rest: serde_json::Map<String, serde_json::Value>,
    }
    let Block { time, rest } = serde_json::from_slice::<Response>(body)
        .map_err(|e| e.to_string())?
        .current;
    let values: Vec<_> = VALUES
        .iter()
        .filter_map(|(theirs, ours)| Some((*ours, rest.get(*theirs)?.as_f64()?)))
        .collect();
    if values.is_empty() {
        return Err("no known values in `current`".to_owned());
    }
    Ok(Current {
        time,
        daylight: rest
            .get("is_day")
            .and_then(serde_json::Value::as_f64)
            .map(|v| v != 0.0),
        values,
    })
}

/// Open-Meteo explains a refused request in `reason`.
pub fn error_reason(body: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    Some(v.get("reason")?.as_str()?.chars().take(200).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn location(pairs: &[(&str, &str)]) -> Result<Location, String> {
        Location::from_settings(|key| {
            let (_, v) = pairs.iter().find(|(k, _)| *k == key)?;
            Some((*v).to_owned())
        })
    }

    #[test]
    fn reads_the_current_block() {
        let body = br#"{"latitude":55.68,"longitude":12.57,"utc_offset_seconds":0,
            "current_units":{"time":"unixtime","temperature_2m":"C"},
            "current":{"time":1798624800,"interval":900,"temperature_2m":-1.5,
              "relative_humidity_2m":87,"pressure_msl":1012.3,"wind_speed_10m":null,
              "is_day":1}}"#;
        assert_eq!(
            parse(body).unwrap(),
            Current {
                time: 1_798_624_800,
                daylight: Some(true),
                values: vec![
                    ("temperature", -1.5),
                    ("humidity", 87.0),
                    ("pressure", 1012.3)
                ],
            }
        );
    }

    #[test]
    fn refuses_answers_without_weather() {
        assert!(parse(b"<html>").is_err());
        assert!(parse(br#"{"current":{"time":1}}"#).is_err());
        let refused = br#"{"error":true,"reason":"Latitude must be in range"}"#;
        assert!(parse(refused).is_err());
        assert_eq!(error_reason(refused).unwrap(), "Latitude must be in range");
        assert_eq!(error_reason(b"<html>"), None);
    }

    #[test]
    fn location_comes_from_settings() {
        let l = location(&[("latitude", "55.68"), ("longitude", "-12.5")]).unwrap();
        assert_eq!(l.name, "home");
        assert!(l
            .url(DEFAULT_API_URL)
            .starts_with("https://api.open-meteo.com/v1/forecast?latitude=55.68&longitude=-12.5&current=temperature_2m,"));
    }

    #[test]
    fn bad_settings_say_what_to_fix() {
        assert!(location(&[]).unwrap_err().contains("latitude"));
        for (lat, lon, name) in [
            ("91", "0", "home"),
            ("NaN", "0", "home"),
            ("55,6", "0", "home"),
            ("0", "181", "home"),
            ("0", "0", "a.b"),
            ("0", "0", "Hjem"),
            ("0", "0", ""),
        ] {
            let got = location(&[("latitude", lat), ("longitude", lon), ("name", name)]);
            assert!(got.is_err(), "{lat} {lon} {name}");
        }
    }
}
