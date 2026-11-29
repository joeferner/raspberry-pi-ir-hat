// The board's page: polls /api/v1/ir (the last ten presses) and
// /api/v1/status every second. Neither waits on anything.

const $ = (id) => document.getElementById(id);

function text(id, value) {
  $(id).textContent = value ?? "—";
}

function duration(seconds) {
  const d = Math.floor(seconds / 86400);
  const h = Math.floor((seconds % 86400) / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  return d ? `${d}d ${h}h` : h ? `${h}h ${m}m` : `${m}m`;
}

function ago(ms) {
  const s = Math.floor(ms / 1000);
  if (s < 2) return "just now";
  if (s < 60) return `${s} s ago`;
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  return `${duration(s)} ago`;
}

function cell(row, value, className) {
  const td = row.insertCell();
  td.textContent = value;
  if (className) td.className = className;
  return td;
}

async function refreshPresses() {
  const r = await fetch("/api/v1/ir", { cache: "no-store" });
  const { commands } = await r.json();
  const body = $("presses");
  body.replaceChildren();
  if (commands.length === 0) {
    cell(body.insertRow(), "Nothing received yet.", "unknown").colSpan = 5;
    return;
  }
  for (const c of commands) {
    const row = body.insertRow();
    cell(row, c.command ?? "unknown", c.command ? "" : "unknown");
    cell(row, c.addr, "code");
    cell(row, c.cmd, "code");
    cell(row, c.repeats);
    cell(row, ago(c.ageMs));
  }
}

async function refreshStatus() {
  const r = await fetch("/api/v1/status", { cache: "no-store" });
  const s = await r.json();
  const ok = s.mqtt_connected;
  $("link").textContent = !s.mqtt_configured
    ? "MQTT not set up"
    : ok ? "Home Assistant connected" : "broker not connected";
  $("link").className = "pill " + (ok ? "good" : "bad");
  text("version", s.version);
  text("uptime", duration(s.uptime_seconds));
  text("mqtt", !s.mqtt_configured ? "not set up" : ok ? "connected" : "not connected");
  text("published", s.events_published);
  text("dropped", s.events_dropped);
  text("hold", `every ${s.hold_repeat_every} repeats`);
}

async function refresh() {
  try {
    await Promise.all([refreshPresses(), refreshStatus()]);
  } catch {
    $("link").textContent = "board offline";
    $("link").className = "pill bad";
  }
}

async function loadSettings() {
  try {
    const r = await fetch("/api/v1/config", { cache: "no-store" });
    const s = await r.json();
    if (!s) return;
    const form = $("settings");
    for (const [k, v] of Object.entries(s)) {
      if (form.elements[k]) form.elements[k].value = v;
    }
  } catch {
    $("settings-note").textContent = "Settings could not be read.";
  }
}

$("settings").addEventListener("submit", async (e) => {
  e.preventDefault();
  const body = Object.fromEntries(new FormData(e.target));
  const r = await fetch("/api/v1/config", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  const outcome = await r.json();
  $("settings-note").textContent = outcome.note;
});

$("restart").addEventListener("click", async () => {
  if (!confirm("Restart the board?")) return;
  const r = await fetch("/api/v1/restart", { method: "POST" });
  $("settings-note").textContent = (await r.json()).note;
});

refresh();
loadSettings();
setInterval(refresh, 1000);
