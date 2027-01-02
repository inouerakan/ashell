#!/usr/bin/env python3
"""Fetch current, 6-day, and 6-hour weather + AQI + wind from Open-Meteo (stdlib only).

Outputs JSON tailored for `shellie` v0.7.0 `<linechart>` widgets, with an atomic
offline fallback cache at `~/.cache/shellie/weather-last.json`.

Location configuration (CLI overrides env):
  --lat / SHELLIE_WEATHER_LAT    (default: -6.9175)
  --lon / SHELLIE_WEATHER_LON    (default: 107.6191)
  --city / SHELLIE_WEATHER_CITY  (default: Bandung)
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

DEFAULT_LAT = -6.9175
DEFAULT_LON = 107.6191
DEFAULT_CITY = "Bandung"
HTTP_TIMEOUT_SECS = 4.0

DAY_NAMES = ["Sen", "Sel", "Rab", "Kam", "Jum", "Sab", "Min"]


def cache_path() -> Path:
    xdg = os.environ.get("XDG_CACHE_HOME", "").strip()
    base = Path(xdg) if xdg else Path.home() / ".cache"
    return base / "shellie" / "weather-last.json"


def wmo_info(code: int, is_day: bool = True) -> tuple[str, str]:
    """Maps a WMO weather interpretation code to `(condition_id, adwaita_symbolic_icon)`."""
    if code == 0:
        return ("Cerah", "weather-clear-symbolic" if is_day else "weather-clear-night-symbolic")
    if code in (1, 2):
        return (
            "Cerah Berawan",
            "weather-few-clouds-symbolic" if is_day else "weather-few-clouds-night-symbolic",
        )
    if code == 3:
        return ("Mendung", "weather-overcast-symbolic")
    if code in (45, 48):
        return ("Berkabut", "weather-fog-symbolic")
    if code in (51, 53, 55, 56, 57):
        return ("Gerimis", "weather-showers-scattered-symbolic")
    if code in (61, 63, 65, 66, 67, 80, 81, 82):
        return ("Hujan", "weather-showers-symbolic")
    if code in (71, 73, 75, 77, 85, 86):
        return ("Salju", "weather-snow-symbolic")
    if code in (95, 96, 99):
        return ("Badai Petir", "weather-storm-symbolic")
    return ("Berawan", "weather-few-clouds-symbolic")


def fetch_json(url: str) -> dict[str, Any]:
    parsed = urllib.parse.urlparse(url)
    if parsed.scheme != "https":
        raise ValueError(f"Unsupported URL scheme: {parsed.scheme}")
    req = urllib.request.Request(url, headers={"User-Agent": "shellie-weather/0.7"})
    with urllib.request.urlopen(req, timeout=HTTP_TIMEOUT_SECS) as resp:
        return json.loads(resp.read().decode("utf-8"))


def short_day(iso_date: str) -> str:
    try:
        d = dt.date.fromisoformat(iso_date)
        return DAY_NAMES[d.weekday()]
    except ValueError:
        return iso_date[-2:] if len(iso_date) >= 2 else iso_date


def safe_round_int(value: Any, default: int = 0) -> int:
    try:
        return int(round(float(value)))
    except (TypeError, ValueError):
        return default


def safe_round_float(value: Any, digits: int = 1, default: float = 0.0) -> float:
    try:
        return round(float(value), digits)
    except (TypeError, ValueError):
        return default


def build_ref_lines(values: list[float | int]) -> list[int]:
    if not values:
        return []
    lo = int(round(min(values)))
    hi = int(round(max(values)))
    if lo == hi:
        return [lo]
    return [lo, hi]


def build_payload(lat: float, lon: float, city: str) -> dict[str, Any]:
    forecast_url = (
        "https://api.open-meteo.com/v1/forecast?"
        + urllib.parse.urlencode(
            {
                "latitude": f"{lat:.4f}",
                "longitude": f"{lon:.4f}",
                "current": "temperature_2m,apparent_temperature,weather_code,wind_speed_10m,is_day",
                "hourly": "temperature_2m,weather_code,wind_speed_10m",
                "daily": "weather_code,temperature_2m_max,temperature_2m_min",
                "timezone": "auto",
                "forecast_days": 6,
            }
        )
    )
    aqi_url = (
        "https://air-quality-api.open-meteo.com/v1/air-quality?"
        + urllib.parse.urlencode(
            {
                "latitude": f"{lat:.4f}",
                "longitude": f"{lon:.4f}",
                "hourly": "us_aqi",
                "timezone": "auto",
                "forecast_days": 2,
            }
        )
    )

    fc = fetch_json(forecast_url)
    aqi_map: dict[str, int] = {}
    try:
        aq = fetch_json(aqi_url)
        aq_hourly = aq.get("hourly") or {}
        aq_times = aq_hourly.get("time") or []
        aq_vals = aq_hourly.get("us_aqi") or []
        for t, v in zip(aq_times, aq_vals):
            if v is not None:
                aqi_map[str(t)[:13]] = safe_round_int(v)
    except (urllib.error.URLError, TimeoutError, ValueError, json.JSONDecodeError):
        pass

    current = fc.get("current") or {}
    is_day = bool(current.get("is_day", 1))
    cur_code = safe_round_int(current.get("weather_code", 0))
    cur_cond, cur_icon = wmo_info(cur_code, is_day=is_day)
    cur_time = str(current.get("time") or "")
    cur_hour_key = cur_time[:13]

    # Daily 6-day forecast
    daily_raw = fc.get("daily") or {}
    d_dates = daily_raw.get("time") or []
    d_codes = daily_raw.get("weather_code") or []
    d_highs = daily_raw.get("temperature_2m_max") or []
    d_lows = daily_raw.get("temperature_2m_min") or []

    daily_items: list[dict[str, Any]] = []
    daily_high: list[int] = []
    daily_low: list[int] = []
    for i in range(min(6, len(d_dates))):
        hi = safe_round_int(d_highs[i] if i < len(d_highs) else 0)
        lo = safe_round_int(d_lows[i] if i < len(d_lows) else 0)
        code = safe_round_int(d_codes[i] if i < len(d_codes) else 0)
        cond, icon = wmo_info(code, is_day=True)
        date_str = str(d_dates[i])
        daily_high.append(hi)
        daily_low.append(lo)
        daily_items.append(
            {
                "date": date_str,
                "day": "Hari ini" if i == 0 else short_day(date_str),
                "icon": icon,
                "condition": cond,
                "high": hi,
                "low": lo,
            }
        )

    # Hourly 6-hour forecast starting at the current local hour
    hourly_raw = fc.get("hourly") or {}
    h_times = hourly_raw.get("time") or []
    h_temps = hourly_raw.get("temperature_2m") or []
    h_codes = hourly_raw.get("weather_code") or []
    h_winds = hourly_raw.get("wind_speed_10m") or []

    start_idx = 0
    if cur_hour_key:
        for i, t in enumerate(h_times):
            if str(t)[:13] >= cur_hour_key:
                start_idx = i
                break

    hourly_items: list[dict[str, Any]] = []
    hourly_temp: list[float] = []
    hourly_aqi: list[int] = []
    hourly_wind: list[float] = []
    for idx in range(start_idx, min(start_idx + 6, len(h_times))):
        t_raw = str(h_times[idx])
        t_key = t_raw[:13]
        hh_label = t_raw[11:16] if len(t_raw) >= 16 else t_raw
        temp = safe_round_float(h_temps[idx] if idx < len(h_temps) else 0.0)
        wind = safe_round_float(h_winds[idx] if idx < len(h_winds) else 0.0)
        aqi = aqi_map.get(t_key, 0)
        code = safe_round_int(h_codes[idx] if idx < len(h_codes) else 0)
        hour_num = safe_round_int(hh_label[:2], 12)
        _, icon = wmo_info(code, is_day=(6 <= hour_num < 18))
        hourly_temp.append(temp)
        hourly_aqi.append(aqi)
        hourly_wind.append(wind)
        hourly_items.append(
            {
                "time": hh_label,
                "icon": icon,
                "temp": safe_round_int(temp),
                "aqi": aqi,
                "wind": safe_round_int(wind),
            }
        )

    now_hm = dt.datetime.now().strftime("%H:%M")
    return {
        "city": city,
        "updated_at": now_hm,
        "stale": False,
        "error": "",
        "condition": cur_cond,
        "icon": cur_icon,
        "temp": safe_round_int(current.get("temperature_2m", 0)),
        "feels_like": safe_round_int(current.get("apparent_temperature", 0)),
        "high": daily_high[0] if daily_high else 0,
        "low": daily_low[0] if daily_low else 0,
        "aqi": hourly_aqi[0] if hourly_aqi else 0,
        "wind": safe_round_float(current.get("wind_speed_10m", 0.0)),
        "daily": daily_items,
        "daily_high": daily_high,
        "daily_low": daily_low,
        "daily_ref": build_ref_lines([*daily_high, *daily_low]),
        "hourly": hourly_items,
        "hourly_temp": hourly_temp,
        "hourly_aqi": hourly_aqi,
        "hourly_wind": hourly_wind,
        "hourly_temp_ref": build_ref_lines(hourly_temp),
        "hourly_aqi_ref": build_ref_lines(hourly_aqi),
        "hourly_wind_ref": build_ref_lines(hourly_wind),
    }


def save_cache(path: Path, data: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".json.tmp")
    tmp.write_text(json.dumps(data, ensure_ascii=False), encoding="utf-8")
    os.replace(tmp, path)


def load_cache(path: Path) -> dict[str, Any] | None:
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
        if isinstance(data, dict):
            return data
    except (OSError, json.JSONDecodeError):
        return None
    return None


def empty_fallback(city: str, err: str) -> dict[str, Any]:
    return {
        "city": city,
        "updated_at": "--:--",
        "stale": True,
        "error": err,
        "condition": "Offline",
        "icon": "weather-overcast-symbolic",
        "temp": 0,
        "feels_like": 0,
        "high": 0,
        "low": 0,
        "aqi": 0,
        "wind": 0.0,
        "daily": [],
        "daily_high": [],
        "daily_low": [],
        "daily_ref": [],
        "hourly": [],
        "hourly_temp": [],
        "hourly_aqi": [],
        "hourly_wind": [],
        "hourly_temp_ref": [],
        "hourly_aqi_ref": [],
        "hourly_wind_ref": [],
    }


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Open-Meteo JSON emitter for shellie")
    parser.add_argument(
        "--lat",
        type=float,
        default=float(os.environ.get("SHELLIE_WEATHER_LAT", DEFAULT_LAT)),
    )
    parser.add_argument(
        "--lon",
        type=float,
        default=float(os.environ.get("SHELLIE_WEATHER_LON", DEFAULT_LON)),
    )
    parser.add_argument(
        "--city",
        type=str,
        default=os.environ.get("SHELLIE_WEATHER_CITY", DEFAULT_CITY),
    )
    return parser.parse_args()


def main() -> int:
    args = parse_args()
    cpath = cache_path()
    try:
        payload = build_payload(args.lat, args.lon, args.city)
        save_cache(cpath, payload)
        print(json.dumps(payload, ensure_ascii=False))
        return 0
    except Exception as exc:  # noqa: BLE001 — always emit valid JSON fallback for <source>
        cached = load_cache(cpath)
        if cached is not None:
            cached["stale"] = True
            cached["error"] = str(exc)
            print(json.dumps(cached, ensure_ascii=False))
            return 0
        print(json.dumps(empty_fallback(args.city, str(exc)), ensure_ascii=False))
        return 0


if __name__ == "__main__":
    sys.exit(main())
