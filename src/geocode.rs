//! Turns a postal code into latitude/longitude using the free Zippopotam.us service.
//! Only the postal code and country are sent. The result is saved in the settings, so this
//! runs once at setup, not every day.

use anyhow::{anyhow, bail, Result};
use serde::Deserialize;

use crate::net;

#[derive(Debug, Clone)]
pub struct Place {
    pub latitude: f64,
    pub longitude: f64,
    pub name: String,
}

#[derive(Deserialize)]
struct Resp {
    places: Vec<RespPlace>,
}

#[derive(Deserialize)]
struct RespPlace {
    #[serde(rename = "place name")]
    name: String,
    #[serde(rename = "state abbreviation", default)]
    state: String,
    latitude: String,
    longitude: String,
}

pub fn lookup(postal_code: &str, country: &str) -> Result<Place> {
    let code: String = postal_code.trim().chars().filter(|c| c.is_ascii_alphanumeric() || *c == ' ').collect();
    let country: String = country.trim().to_ascii_lowercase().chars().filter(|c| c.is_ascii_alphabetic()).collect();
    if code.is_empty() {
        bail!("Enter a zipcode first.");
    }
    let country = if country.is_empty() { "us".to_string() } else { country };
    let url = format!("https://api.zippopotam.us/{country}/{}", code.replace(' ', "%20"));
    let resp: Resp = net::get_json(&url).map_err(|e| {
        if format!("{e:#}").contains("404") {
            anyhow!("Zipcode {code} wasn't found for country {}.", country.to_uppercase())
        } else {
            anyhow!("Couldn't reach the zipcode lookup service: {e:#}")
        }
    })?;
    let p = resp.places.into_iter().next().ok_or_else(|| anyhow!("No place found for {code}"))?;
    Ok(Place {
        latitude: p.latitude.parse()?,
        longitude: p.longitude.parse()?,
        name: if p.state.is_empty() { p.name } else { format!("{}, {}", p.name, p.state) },
    })
}
