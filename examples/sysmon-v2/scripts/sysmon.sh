#!/usr/bin/env bash
set -euo pipefail

# shellie example: sysmon-v2 (v0.7.0)
# Reads /proc/stat, /proc/meminfo, df, thermal zone, loadavg, uptime,
# and keeps a 20-point ring buffer for CPU% and RAM% history.

RUNTIME_DIR="${XDG_RUNTIME_DIR:-/tmp}"
PREV_STAT="${RUNTIME_DIR}/shellie-sysmon-prev.stat"
HIST_FILE="${RUNTIME_DIR}/shellie-sysmon-hist.json"
MAX_POINTS=20

# --- CPU % (delta against previous sample) ---
read -r _ u1 n1 s1 i1 w1 q1 sq1 st1 _ _ < /proc/stat
total=$((u1 + n1 + s1 + i1 + w1 + q1 + sq1 + st1))
idle=$((i1 + w1))

cpu=0
if [[ -f "${PREV_STAT}" ]]; then
  read -r prev_total prev_idle < "${PREV_STAT}" || true
  dt=$((total - ${prev_total:-0}))
  di=$((idle - ${prev_idle:-0}))
  if (( dt > 0 )); then
    cpu=$(( (100 * (dt - di)) / dt ))
  fi
fi
printf '%s %s\n' "${total}" "${idle}" > "${PREV_STAT}.tmp"
mv -f "${PREV_STAT}.tmp" "${PREV_STAT}"
(( cpu < 0 )) && cpu=0
(( cpu > 100 )) && cpu=100

# --- RAM % & GiB ---
mem_total_kb=$(awk '/^MemTotal:/ {print $2}' /proc/meminfo)
mem_avail_kb=$(awk '/^MemAvailable:/ {print $2}' /proc/meminfo)
mem_used_kb=$((mem_total_kb - mem_avail_kb))
mem_pct=0
if (( mem_total_kb > 0 )); then
  mem_pct=$(( (100 * mem_used_kb) / mem_total_kb ))
fi
mem_used_gb=$(awk -v kb="${mem_used_kb}" 'BEGIN { printf "%.1f", kb / 1048576 }')
mem_total_gb=$(awk -v kb="${mem_total_kb}" 'BEGIN { printf "%.1f", kb / 1048576 }')

# --- Disk (/) --- (index from right so empty or spaced filesystem names never shift columns)
read -r disk_total disk_used disk_pct_raw < <(df -hP / | awk 'NR==2 {print $(NF-4), $(NF-3), $(NF-1)}')
disk_pct="${disk_pct_raw%\%}"
[[ "${disk_pct}" =~ ^[0-9]+$ ]] || disk_pct=0

# --- Thermal zone (°C) ---
temp_c=0
for z in /sys/class/thermal/thermal_zone*/temp; do
  if [[ -r "${z}" ]]; then
    raw_t=$(< "${z}")
    if [[ "${raw_t}" =~ ^[0-9]+$ ]] && (( raw_t > 0 )); then
      t=$(( raw_t / 1000 ))
      if (( t > temp_c )); then
        temp_c=${t}
      fi
    fi
  fi
done

# --- Load average ---
read -r load1 load5 load15 _ < /proc/loadavg

# --- Uptime ---
read -r up_secs _ < /proc/uptime
up_int=${up_secs%.*}
up_d=$(( up_int / 86400 ))
up_h=$(( (up_int % 86400) / 3600 ))
up_m=$(( (up_int % 3600) / 60 ))
if (( up_d > 0 )); then
  uptime_str="${up_d}h ${up_h}j ${up_m}m"
elif (( up_h > 0 )); then
  uptime_str="${up_h}j ${up_m}m"
else
  uptime_str="${up_m}m"
fi

# --- 20-point ring buffer for cpu_history & ram_history ---
cpu_csv="${cpu}"
ram_csv="${mem_pct}"
if [[ -f "${HIST_FILE}" ]]; then
  old_cpu=$(awk -F'[][]' '/"cpu_history"/ {print $2}' "${HIST_FILE}" | tr -d ' ')
  old_ram=$(awk -F'[][]' '/"ram_history"/ {print $2}' "${HIST_FILE}" | tr -d ' ')
  [[ -n "${old_cpu}" ]] && cpu_csv="${old_cpu},${cpu}"
  [[ -n "${old_ram}" ]] && ram_csv="${old_ram},${mem_pct}"
fi

trim_csv() {
  local csv="$1"
  local max="$2"
  echo "${csv}" | awk -F',' -v max="${max}" '{
    start = (NF > max) ? NF - max + 1 : 1;
    out = "";
    for (i = start; i <= NF; i++) {
      if ($i ~ /^[0-9]+$/) {
        out = (out == "") ? $i : out "," $i;
      }
    }
    print out;
  }'
}

cpu_hist=$(trim_csv "${cpu_csv}" "${MAX_POINTS}")
ram_hist=$(trim_csv "${ram_csv}" "${MAX_POINTS}")

cat > "${HIST_FILE}.tmp" <<EOF
{
  "cpu_history": [${cpu_hist}],
  "ram_history": [${ram_hist}]
}
EOF
mv -f "${HIST_FILE}.tmp" "${HIST_FILE}"

cat <<EOF
{
  "cpu": ${cpu},
  "mem_pct": ${mem_pct},
  "mem_used_gb": "${mem_used_gb}",
  "mem_total_gb": "${mem_total_gb}",
  "disk_pct": ${disk_pct},
  "disk_used": "${disk_used}",
  "disk_total": "${disk_total}",
  "temp_c": ${temp_c},
  "load1": "${load1}",
  "load5": "${load5}",
  "load15": "${load15}",
  "uptime": "${uptime_str}",
  "cpu_history": [${cpu_hist}],
  "ram_history": [${ram_hist}]
}
EOF
