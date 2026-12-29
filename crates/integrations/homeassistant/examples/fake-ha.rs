//! A stand-in Home Assistant for the desktop UI:
//! `cargo run -p homeassistant --features testing --example fake-ha -- 127.0.0.1:8124 token`.
//! It has a receiver (`media_player.theater_receiver`) whose volume, mute, input and power follow the remote; it also has a few scripts, a button and scenes,
//! and an air conditioner (`climate.daikin`).

use serde_json::json;

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let addr = args.next().unwrap_or_else(|| "127.0.0.1:8124".into());
    let token = args.next().unwrap_or_else(|| "token".into());
    let fake = homeassistant::testing::FakeHa::start_on(&addr, &token).await;
    fake.set_entity(
        "media_player.theater_receiver",
        "on",
        json!({
            "friendly_name": "Theater Receiver", "device_class": "receiver", "supported_features": 69004,
            "source_list": ["ANDROID TV", "Bluetooth", "HEOS Music", "KODI", "NET", "PLAYSTATION 5", "XBOX 360"],
            "source": "KODI", "volume_level": 0.56, "is_volume_muted": false,
        }),
    );
    fake.set_entity("light.theater_remote_keys", "off", json!({ "friendly_name": "Remote Keys" }));
    for (id, name) in [("script.goodnight", "Goodnight"), ("script.movie_night", "Movie night"), ("button.garage_door", "Garage door"), ("scene.dim_lights", "Dim lights"), ("scene.all_off", "All off")] {
        fake.set_entity(id, "unknown", json!({ "friendly_name": name }));
    }
    fake.set_entity(
        "climate.daikin",
        "cool",
        json!({
            "friendly_name": "Living room", "hvac_modes": ["off", "cool", "dry", "fan_only", "auto"], "min_temp": 16, "max_temp": 30, "target_temp_step": 1, "temperature": 24,
            "current_temperature": 27.5, "current_humidity": 68, "fan_mode": "auto", "fan_modes": ["auto", "low", "medium", "high"], "swing_mode": "vertical", "swing_modes": ["off", "vertical", "horizontal", "both"],
        }),
    );
    println!("FakeHa on {} (token {token:?})", fake.config().url);
    tokio::signal::ctrl_c().await.ok();
}
