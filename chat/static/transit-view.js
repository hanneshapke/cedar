'use strict';

// Trip display for cedar's `plan_trip` tool, shared by every UI. The tool's result is a
// JSON object, {"title"?, "from", "to", "depart_at"? | "arrive_by"?, "recommendation": {"mode",
// "option", "reason"}, "options": [...], "unavailable"?: [{"mode", "reason"}], "attribution"}, and
// this turns it into a card: the recommendation, a map of the chosen option's route, the options to
// choose from, and the chosen one's steps (for transit, each walk and ride with its line).
//
//   cedarTransit.parse(output) -> spec | null   the validated result, or null if it isn't a usable trip
//   cedarTransit.element(spec) -> HTMLElement   the card; the map is drawn once the library has loaded
//
// It uses map-view.js (loaded first) for Leaflet and the base map. Everything in the result came from
// the model or the trip planner, so text is only ever set as text, colors must be #rrggbb, numbers
// are checked, and paths (encoded polylines, precision 5) are decoded with bounds checks.

const cedarTransit = (() => {
  const MAX_TEXT = 200;
  const MAX_OPTIONS = 8;
  const MAX_LEGS = 30;
  const MAX_POINTS = 2000;
  const MODES = new Set(['transit', 'walk', 'drive', 'rideshare']);
  const MODE_LABEL = {
    transit: 'transit.mode.transit', walk: 'transit.mode.walk', drive: 'transit.mode.drive', rideshare: 'transit.mode.rideshare',
  };
  /** The recommendation's line, per mode. */
  const TAKE = {
    transit: 'transit.take.transit', walk: 'transit.take.walk', drive: 'transit.take.drive', rideshare: 'transit.take.rideshare',
  };
  /** The one step of a trip without legs, per mode. */
  const GO_TO = { walk: 'transit.goTo.walk', drive: 'transit.goTo.drive', rideshare: 'transit.goTo.rideshare' };
  // Leg modes as MOTIS names them (lowercased), grouped by the icon and word they get.
  const LEG_KIND = {
    walk: 'walk', bike: 'bike', rental: 'bike', car: 'drive', car_parking: 'drive', odm: 'drive', flex: 'bus',
    bus: 'bus', coach: 'bus', tram: 'tram', cable_car: 'tram', funicular: 'tram', areal_lift: 'tram',
    subway: 'subway', metro: 'subway', ferry: 'ferry', airplane: 'plane',
    rail: 'train', suburban: 'train', highspeed_rail: 'train', long_distance: 'train', night_rail: 'train',
    regional_rail: 'train', regional_fast_rail: 'train',
  };
  const KIND_LABEL = {
    walk: 'transit.kind.walk', bike: 'transit.kind.bike', drive: 'transit.kind.drive', bus: 'transit.kind.bus',
    tram: 'transit.kind.tram', subway: 'transit.kind.subway', ferry: 'transit.kind.ferry', plane: 'transit.kind.plane',
    train: 'transit.kind.train', other: 'transit.kind.other',
  };
  // 24×24 icons, stroked with currentColor. Constant markup, never built from the result.
  const ICONS = {
    walk: 'M6.46 23.43 9.32 9.21 8.2 9.69V13.26H5.46V7.89L10.59 5.7Q11.09 5.51 11.57 5.44Q12.05 5.38 12.5 5.5Q12.98 5.61 13.37 5.88Q13.75 6.16 14.03 6.61L15.04 8.26Q15.74 9.41 16.85 9.97Q17.96 10.53 19.47 10.53V13.26Q17.56 13.26 16.13 12.66Q14.7 12.05 13.74 11.03L13.3 13.3L15.39 15.29V23.43H12.65V17.17L11.07 15.61L9.34 23.43ZM13.61 5.32Q12.64 5.32 11.98 4.65Q11.31 3.99 11.31 3.02Q11.31 2.04 11.98 1.38Q12.64 .71 13.61 .71Q14.58 .71 15.25 1.38Q15.93 2.04 15.93 3.02Q15.93 3.99 15.25 4.65Q14.58 5.32 13.61 5.32Z',
    bike: 'M15.73 5.3Q14.76 5.3 14.09 4.63Q13.41 3.95 13.41 2.99Q13.41 2.02 14.09 1.35Q14.76 .67 15.73 .67Q16.7 .67 17.37 1.35Q18.05 2.02 18.05 2.99Q18.05 3.95 17.37 4.63Q16.7 5.3 15.73 5.3ZM11.1 10.37 13.3 12.66V19.23H10.7V13.92L5.89 9.66L10.35 5.12Q10.71 4.75 11.12 4.59Q11.53 4.43 12.06 4.43Q12.58 4.43 13 4.58Q13.43 4.73 13.8 5.12L15.75 7.05Q16.49 7.8 17.45 8.15Q18.41 8.5 19.48 8.5V11.11Q17.88 11.11 16.43 10.55Q14.98 9.99 13.84 8.87L13.21 8.26ZM4.34 11.95Q6.59 11.95 8.16 13.52Q9.73 15.09 9.73 17.34Q9.73 19.59 8.16 21.16Q6.59 22.73 4.34 22.73Q2.09 22.73 .52 21.16Q-1.05 19.59 -1.05 17.34Q-1.05 15.09 .52 13.52Q2.09 11.95 4.34 11.95ZM4.34 20.75Q5.76 20.75 6.76 19.76Q7.75 18.76 7.75 17.34Q7.75 15.92 6.76 14.92Q5.76 13.93 4.34 13.93Q2.91 13.93 1.92 14.92Q.93 15.92 .93 17.34Q.93 18.76 1.92 19.76Q2.91 20.75 4.34 20.75ZM19.66 11.95Q21.91 11.95 23.48 13.52Q25.05 15.09 25.05 17.34Q25.05 19.59 23.48 21.16Q21.91 22.73 19.66 22.73Q17.41 22.73 15.84 21.16Q14.27 19.59 14.27 17.34Q14.27 15.09 15.84 13.52Q17.41 11.95 19.66 11.95ZM19.66 20.75Q21.09 20.75 22.08 19.76Q23.07 18.76 23.07 17.34Q23.07 15.92 22.08 14.92Q21.09 13.93 19.66 13.93Q18.24 13.93 17.24 14.92Q16.25 15.92 16.25 17.34Q16.25 18.76 17.24 19.76Q18.24 20.75 19.66 20.75Z',
    drive: 'M6.06 19.5V21.5H2.46V11.92L5.09 4.5H18.91L21.54 11.93V21.5H17.94V19.5ZM5.84 9.74H18.16L17.18 6.98H6.82ZM7.49 16.05Q8.14 16.05 8.61 15.58Q9.08 15.11 9.08 14.46Q9.08 13.82 8.61 13.35Q8.14 12.88 7.49 12.88Q6.85 12.88 6.38 13.35Q5.91 13.82 5.91 14.46Q5.91 15.11 6.38 15.58Q6.85 16.05 7.49 16.05ZM16.51 16.05Q17.15 16.05 17.62 15.58Q18.09 15.11 18.09 14.46Q18.09 13.82 17.62 13.35Q17.15 12.88 16.51 12.88Q15.86 12.88 15.39 13.35Q14.92 13.82 14.92 14.46Q14.92 15.11 15.39 15.58Q15.86 16.05 16.51 16.05Z',
    rideshare: 'M6.06 19.5V21.5H2.46V11.92L5.09 4.5H8.74V2.32H15.26V4.5H18.91L21.54 11.93V21.5H17.94V19.5ZM5.84 9.74H18.16L17.18 6.98H6.82ZM7.49 16.05Q8.14 16.05 8.61 15.58Q9.08 15.11 9.08 14.46Q9.08 13.82 8.61 13.35Q8.14 12.88 7.49 12.88Q6.85 12.88 6.38 13.35Q5.91 13.82 5.91 14.46Q5.91 15.11 6.38 15.58Q6.85 16.05 7.49 16.05ZM16.51 16.05Q17.15 16.05 17.62 15.58Q18.09 15.11 18.09 14.46Q18.09 13.82 17.62 13.35Q17.15 12.88 16.51 12.88Q15.86 12.88 15.39 13.35Q14.92 13.82 14.92 14.46Q14.92 15.11 15.39 15.58Q15.86 16.05 16.51 16.05Z',
    bus: 'M4.41 21.71V18.41Q3.96 17.82 3.73 17.18Q3.5 16.53 3.5 15.84V6.01Q3.5 3.66 5.51 2.61Q7.52 1.55 12 1.55Q16.52 1.55 18.51 2.6Q20.5 3.64 20.5 6.01V15.84Q20.5 16.53 20.27 17.18Q20.04 17.82 19.59 18.41V21.71H16.03V19.71H7.97V21.71ZM5.98 10H18.02V7.21H5.98ZM8.49 16.35Q9.16 16.35 9.64 15.87Q10.12 15.39 10.12 14.72Q10.12 14.05 9.64 13.57Q9.16 13.09 8.49 13.09Q7.82 13.09 7.34 13.57Q6.87 14.05 6.87 14.72Q6.87 15.38 7.34 15.87Q7.82 16.35 8.49 16.35ZM15.51 16.35Q16.18 16.35 16.66 15.87Q17.13 15.39 17.13 14.72Q17.13 14.05 16.66 13.57Q16.18 13.09 15.51 13.09Q14.84 13.09 14.36 13.57Q13.88 14.05 13.88 14.72Q13.88 15.38 14.36 15.87Q14.84 16.35 15.51 16.35Z',
    tram: 'M3.5 17.62V8Q3.5 5.32 5.61 4.46Q7.72 3.61 10.91 3.52L11.65 2.02H6.74V.39H17.26V2.02H13.86L13.09 3.52Q16.31 3.61 18.41 4.44Q20.5 5.27 20.5 8V17.62Q20.5 19.28 19.37 20.45Q18.24 21.61 16.61 21.64L18.26 23.29V23.88H15.89L13.66 21.66H10.34L8.11 23.88H5.74V23.29L7.39 21.64Q5.76 21.61 4.63 20.45Q3.5 19.28 3.5 17.62ZM11.98 18.29Q12.64 18.29 13.12 17.82Q13.59 17.35 13.59 16.69Q13.59 16.02 13.12 15.55Q12.65 15.08 11.98 15.08Q11.31 15.08 10.84 15.55Q10.37 16.01 10.37 16.68Q10.37 17.35 10.84 17.82Q11.31 18.29 11.98 18.29ZM5.98 11.95H18.02V9.16H5.98Z',
    subway: 'M5.63 21.7V20.46L7.17 19.46Q5.63 19.39 4.56 18.24Q3.5 17.09 3.5 15.5V5.84Q3.5 3.54 5.55 2.46Q7.61 1.38 12 1.38Q16.54 1.38 18.52 2.42Q20.5 3.46 20.5 5.84V15.5Q20.5 17.09 19.44 18.24Q18.37 19.39 16.83 19.46L18.37 20.46V21.7ZM5.98 9.82H10.91V7.04H5.98ZM13.13 9.82H18.02V7.04H13.13ZM8.47 16.13Q9.14 16.13 9.61 15.66Q10.08 15.19 10.08 14.52Q10.08 13.86 9.61 13.38Q9.14 12.91 8.47 12.91Q7.8 12.91 7.33 13.38Q6.87 13.86 6.87 14.52Q6.87 15.19 7.33 15.66Q7.8 16.13 8.47 16.13ZM15.53 16.13Q16.2 16.13 16.67 15.66Q17.13 15.19 17.13 14.52Q17.13 13.86 16.67 13.38Q16.2 12.91 15.53 12.91Q14.86 12.91 14.39 13.38Q13.92 13.86 13.92 14.52Q13.92 15.19 14.39 15.66Q14.86 16.13 15.53 16.13Z',
    train: 'M3.5 15.62V5.96Q3.5 4.49 4.22 3.6Q4.94 2.72 6.12 2.26Q7.31 1.79 8.84 1.65Q10.37 1.5 12 1.5Q13.65 1.5 15.19 1.65Q16.72 1.79 17.9 2.26Q19.08 2.72 19.79 3.6Q20.5 4.49 20.5 5.96V15.62Q20.5 17.28 19.37 18.44Q18.24 19.61 16.61 19.64L18.26 21.29V21.88H15.89L13.66 19.66H10.34L8.11 21.88H5.74V21.29L7.39 19.64Q5.76 19.61 4.63 18.44Q3.5 17.28 3.5 15.62ZM5.98 9.95H10.91V7.16H5.98ZM13.13 9.95H18.02V7.16H13.13ZM8.49 16.29Q9.16 16.29 9.64 15.82Q10.12 15.34 10.12 14.66Q10.12 13.99 9.64 13.51Q9.16 13.04 8.49 13.04Q7.82 13.04 7.34 13.51Q6.87 13.99 6.87 14.66Q6.87 15.34 7.34 15.82Q7.82 16.29 8.49 16.29ZM15.51 16.29Q16.18 16.29 16.66 15.82Q17.13 15.34 17.13 14.66Q17.13 13.99 16.66 13.51Q16.18 13.04 15.51 13.04Q14.84 13.04 14.36 13.51Q13.88 13.99 13.88 14.66Q13.88 15.34 14.36 15.82Q14.84 16.29 15.51 16.29Z',
    ferry: 'M4.48 22.93H2.07V20.16H4.48Q5.49 20.16 6.42 19.84Q7.34 19.53 8.09 18.95Q8.87 19.53 9.87 19.82Q10.87 20.1 12 20.1Q13.13 20.1 14.13 19.82Q15.12 19.53 15.89 18.95Q16.64 19.53 17.57 19.84Q18.51 20.16 19.52 20.16H21.93V22.93H19.52Q18.6 22.93 17.68 22.7Q16.76 22.48 15.88 22.03Q15.01 22.48 14.02 22.7Q13.03 22.93 12 22.93Q10.97 22.93 9.98 22.7Q8.99 22.48 8.12 22.03Q7.24 22.48 6.32 22.7Q5.4 22.93 4.48 22.93ZM8.17 17.3Q7.27 18.12 5.98 18.47Q4.7 18.82 3.07 18.72L1.46 11.54L3.77 10.45V3.12H8.27V1.12H15.73V3.12H20.23V10.45L22.54 11.54L20.93 18.72Q19.3 18.82 18.02 18.47Q16.73 18.12 15.83 17.3Q15.12 18.01 14.09 18.33Q13.06 18.65 12 18.65Q10.94 18.65 9.91 18.33Q8.88 18.01 8.17 17.3ZM12.02 15.88Q12.79 15.88 13.54 15.72Q14.28 15.57 14.89 15.1L15.88 14.31L16.76 14.98Q17.2 15.32 17.72 15.49Q18.24 15.65 18.77 15.74L19.4 12.97L12 10.76L4.62 12.97L5.25 15.74Q5.78 15.65 6.3 15.49Q6.82 15.32 7.25 14.98L8.14 14.31L9.13 15.1Q9.72 15.58 10.48 15.73Q11.24 15.88 12.02 15.88ZM6.54 9.48 12 7.85 17.46 9.45V5.89H6.54ZM12.02 16.01Q11.24 16.01 10.51 15.81Q9.77 15.6 9.19 15.09L8.17 14.22L7.25 14.96Q6.85 15.28 6.37 15.46Q5.88 15.63 5.4 15.75L4.68 12.79L12 10.63L19.34 12.79L18.62 15.75Q18.13 15.63 17.65 15.46Q17.17 15.28 16.76 14.96L15.85 14.22L14.82 15.09Q14.23 15.58 13.51 15.79Q12.79 16.01 12.02 16.01Z',
    plane: 'M6.39 22.88V19.6L9.56 17.4V14.34L1.12 17.69V13.83L9.56 7.97V3.56Q9.56 2.55 10.27 1.83Q10.99 1.12 12 1.12Q13.01 1.12 13.74 1.83Q14.46 2.55 14.46 3.56V7.97L22.88 13.83V17.69L14.46 14.34V17.4L17.63 19.6V22.88L12 21.21Z',
    other: 'M12 22.88Q9.74 22.88 7.75 22.03Q5.76 21.18 4.29 19.71Q2.82 18.24 1.97 16.25Q1.12 14.26 1.12 12Q1.12 9.73 1.97 7.74Q2.83 5.75 4.3 4.28Q5.77 2.8 7.76 1.96Q9.74 1.12 12 1.12Q14.27 1.12 16.26 1.96Q18.25 2.8 19.72 4.28Q21.2 5.75 22.04 7.74Q22.88 9.74 22.88 12Q22.88 14.27 22.04 16.25Q21.2 18.23 19.72 19.7Q18.25 21.17 16.26 22.03Q14.27 22.88 12 22.88Z',
    transit: 'M5.63 21.7V20.46L7.17 19.46Q5.63 19.39 4.56 18.24Q3.5 17.09 3.5 15.5V5.84Q3.5 3.54 5.55 2.46Q7.61 1.38 12 1.38Q16.54 1.38 18.52 2.42Q20.5 3.46 20.5 5.84V15.5Q20.5 17.09 19.44 18.24Q18.37 19.39 16.83 19.46L18.37 20.46V21.7ZM5.98 9.82H10.91V7.04H5.98ZM13.13 9.82H18.02V7.04H13.13ZM8.47 16.13Q9.14 16.13 9.61 15.66Q10.08 15.19 10.08 14.52Q10.08 13.86 9.61 13.38Q9.14 12.91 8.47 12.91Q7.8 12.91 7.33 13.38Q6.87 13.86 6.87 14.52Q6.87 15.19 7.33 15.66Q7.8 16.13 8.47 16.13ZM15.53 16.13Q16.2 16.13 16.67 15.66Q17.13 15.19 17.13 14.52Q17.13 13.86 16.67 13.38Q16.2 12.91 15.53 12.91Q14.86 12.91 14.39 13.38Q13.92 13.86 13.92 14.52Q13.92 15.19 14.39 15.66Q14.86 16.13 15.53 16.13Z',
  };

  function el(tag, className, text) {
    const e = document.createElement(tag);
    if (className) e.className = className;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  function icon(kind) {
    const ns = 'http://www.w3.org/2000/svg';
    const svg = document.createElementNS(ns, 'svg');
    svg.setAttribute('viewBox', '0 0 24 24');
    svg.setAttribute('class', 'cedar-trip-icon');
    svg.setAttribute('aria-hidden', 'true');
    const path = document.createElementNS(ns, 'path');
    path.setAttribute('d', ICONS[kind] || ICONS.other);
    path.setAttribute('fill', 'currentColor');
    path.setAttribute('stroke', 'none');
    svg.append(path);
    return svg;
  }

  const str = (v) => (typeof v === 'string' && v.trim() ? v.trim().slice(0, MAX_TEXT) : '');
  const num = (v, max = 1e7) => (typeof v === 'number' && Number.isFinite(v) && v >= 0 && v <= max ? v : null);
  const coordinate = (v, limit) => typeof v === 'number' && Number.isFinite(v) && Math.abs(v) <= limit;
  const color = (v) => (typeof v === 'string' && /^#[0-9a-f]{6}$/i.test(v) ? v.toLowerCase() : '');
  const time = (v) => {
    const t = typeof v === 'string' ? Date.parse(v) : NaN;
    return Number.isFinite(t) ? new Date(t) : null;
  };

  /** Points from an encoded polyline with precision 5, or [] if it doesn't decode cleanly. */
  function decode(s) {
    if (typeof s !== 'string' || s.length > 20000) return [];
    const points = [];
    let i = 0; let lat = 0; let lon = 0;
    const next = () => {
      let result = 0; let shift = 0; let b;
      do {
        if (i >= s.length || shift > 30) return null;
        b = s.charCodeAt(i++) - 63;
        if (b < 0 || b > 63) return null;
        result |= (b & 0x1f) << shift;
        shift += 5;
      } while (b >= 0x20);
      return result & 1 ? ~(result >> 1) : result >> 1;
    };
    while (i < s.length && points.length < MAX_POINTS) {
      const dlat = next(); const dlon = next();
      if (dlat === null || dlon === null) return [];
      lat += dlat; lon += dlon;
      const p = [lat / 1e5, lon / 1e5];
      if (!coordinate(p[0], 90) || !coordinate(p[1], 180)) return [];
      points.push(p);
    }
    return points;
  }

  function place(p) {
    if (!p || !coordinate(p.latitude, 90) || !coordinate(p.longitude, 180)) return null;
    return { label: str(p.label) || `${p.latitude.toFixed(4)}, ${p.longitude.toFixed(4)}`, latitude: p.latitude, longitude: p.longitude };
  }

  function leg(l) {
    if (!l || typeof l !== 'object') return null;
    const mode = str(l.mode).toLowerCase();
    return {
      kind: LEG_KIND[mode] || 'other',
      from: str(l.from), to: str(l.to),
      depart: time(l.depart), arrive: time(l.arrive),
      minutes: num(l.duration_min) ?? 0,
      route: str(l.route).slice(0, 24), headsign: str(l.headsign), agency: str(l.agency),
      color: color(l.color), stops: num(l.stops, 1000), meters: num(l.distance_m),
      path: decode(l.path),
    };
  }

  function option(o) {
    if (!o || !MODES.has(o.mode)) return null;
    const minutes = num(o.duration_min);
    if (minutes === null) return null;
    const legs = o.mode === 'transit' && Array.isArray(o.legs) ? o.legs.slice(0, MAX_LEGS).map(leg).filter(Boolean) : [];
    const cost = o.cost && num(o.cost.low) !== null && num(o.cost.high) !== null
      ? { low: o.cost.low, high: o.cost.high, currency: str(o.cost.currency).slice(0, 3).toUpperCase() || 'USD' }
      : null;
    return {
      mode: o.mode, minutes, legs, cost,
      depart: time(o.depart), arrive: time(o.arrive),
      transfers: num(o.transfers, 50), walkMinutes: num(o.walk_min),
      km: num(o.distance_km, 1e5), meters: num(o.distance_m),
      note: str(o.note), path: decode(o.path),
    };
  }

  /** The trip described by a `plan_trip` result, or null if `output` isn't one with an option. */
  function parse(output) {
    let data;
    try { data = JSON.parse(output); } catch { return null; }
    if (!data || typeof data !== 'object' || !Array.isArray(data.options)) return null;
    const from = place(data.from); const to = place(data.to);
    if (!from || !to) return null;
    // Keep each option's index in the result, which the recommendation refers to.
    const options = [];
    data.options.slice(0, MAX_OPTIONS).forEach((o, index) => {
      const parsed = option(o);
      if (parsed) options.push({ ...parsed, index });
    });
    if (!options.length) return null;
    const rec = data.recommendation || {};
    const recommended = options.find((o) => o.index === rec.option) || null;
    const unavailable = (Array.isArray(data.unavailable) ? data.unavailable : [])
      .filter((u) => u && MODES.has(u.mode) && !options.some((o) => o.mode === u.mode))
      .slice(0, 4)
      .map((u) => ({ mode: u.mode, reason: str(u.reason) }));
    let timeZone;
    try {
      if (str(data.time_zone)) timeZone = new Intl.DateTimeFormat(cedarI18n.locale, { timeZone: data.time_zone }).resolvedOptions().timeZone;
    } catch { /* an unknown zone: the viewer's is used */ }
    return {
      title: str(data.title), from, to, timeZone,
      departAt: time(data.depart_at), arriveBy: time(data.arrive_by),
      options, recommended, reason: recommended ? str(rec.reason) : '',
      unavailable, attribution: str(data.attribution),
    };
  }

  // -- formatting -----------------------------------------------------------------------------

  /** `d` as a time of day in the trip's time zone when the planner gave one, else the viewer's. */
  const clock = (spec, d, opts = {}) => d.toLocaleString(cedarI18n.locale, { hour: 'numeric', minute: '2-digit', timeZone: spec.timeZone, ...opts });
  function duration(min) {
    if (min < 60) return tr('transit.min', { min });
    const h = Math.floor(min / 60); const m = min % 60;
    return m ? tr('transit.hMin', { h, min: m }) : tr('transit.h', { h });
  }
  /** `meters` as "850 m" or, from a kilometer on, "1.2 km" (with the locale's decimal sign). */
  const meters = (m) => (m >= 1000
    ? `${cedarI18n.number(m / 1000, { minimumFractionDigits: 1, maximumFractionDigits: 1 })} km`
    : `${cedarI18n.number(Math.round(m))} m`);
  const distance = (o) => (o.km !== null ? `${cedarI18n.number(o.km)} km` : o.meters !== null ? meters(o.meters) : '');
  function money(cost) {
    let price;
    try {
      const whole = Number.isInteger(cost.low) && Number.isInteger(cost.high);
      const fmt = new Intl.NumberFormat(cedarI18n.locale, {
        style: 'currency', currency: cost.currency, minimumFractionDigits: whole ? 0 : 2, maximumFractionDigits: 2,
      });
      price = cost.low === cost.high ? fmt.format(cost.low) : fmt.formatRange(cost.low, cost.high);
    } catch {
      // A currency code Intl doesn't know: the code and the plain numbers.
      price = `${cost.currency} ${cedarI18n.number(cost.low)}${cost.low === cost.high ? '' : `–${cedarI18n.number(cost.high)}`}`;
    }
    return tr('transit.about', { price });
  }
  /** Black or white, whichever reads better on `hex`. */
  function ink(hex) {
    const [r, g, b] = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255);
    return 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.55 ? '#111' : '#fff';
  }

  /** "U5" on its line color, or the leg's kind when it has no line name. */
  function badge(l) {
    const b = el('span', 'cedar-trip-line');
    b.append(icon(l.kind));
    if (l.route) b.append(el('span', '', l.route));
    if (l.color) { b.style.background = l.color; b.style.color = ink(l.color); b.classList.add('colored'); }
    return b;
  }

  /** The facts under an option's name: its times, transfers, distance or price. */
  function facts(spec, o) {
    const out = [];
    if (o.depart && o.arrive) out.push(`${clock(spec, o.depart)} – ${clock(spec, o.arrive)}`);
    if (o.mode === 'transit') {
      if (o.transfers !== null) out.push(o.transfers === 0 ? tr('transit.direct') : tr('transit.transfers', { count: o.transfers }));
      if (o.walkMinutes) out.push(tr('transit.walkMin', { min: o.walkMinutes }));
    } else {
      const d = distance(o);
      if (d) out.push(d);
    }
    if (o.cost) out.push(money(o.cost));
    return out.join(' · ');
  }

  // -- the map ----------------------------------------------------------------------------------

  /** The lines to draw for `o`: each transit leg in its color, walks dashed, a car route solid. */
  function lines(spec, o) {
    if (o.mode === 'transit') {
      return o.legs.filter((l) => l.path.length > 1).map((l) => ({
        points: l.path, walk: l.kind === 'walk', color: l.kind === 'walk' ? '' : l.color,
      }));
    }
    // A rideshare drives the car's route.
    const path = o.path.length > 1 ? o.path : (spec.options.find((x) => x.mode === 'drive')?.path || []);
    return path.length > 1 ? [{ points: path, walk: o.mode === 'walk', color: '' }] : [];
  }

  function endPin(L, text, cls) {
    const body = el('span', `cedar-pin ${cls}`);
    body.append(el('span', 'cedar-pin-n', text));
    return L.divIcon({ html: body, className: 'cedar-pin-icon', iconSize: [30, 38], iconAnchor: [15, 37] });
  }

  function draw(L, canvas, spec, tilesFailed) {
    const map = L.map(canvas, { scrollWheelZoom: false });
    map.setView([spec.from.latitude, spec.from.longitude], 12);
    cedarMap.tiles(L).addTo(map).once('tileerror', tilesFailed);
    const accent = getComputedStyle(canvas).getPropertyValue('--accent').trim() || '#0f1413';
    const routes = L.layerGroup().addTo(map);
    const a = [spec.from.latitude, spec.from.longitude]; const b = [spec.to.latitude, spec.to.longitude];
    L.marker(a, { icon: endPin(L, 'A', 'start'), title: spec.from.label, alt: spec.from.label }).addTo(map);
    L.marker(b, { icon: endPin(L, 'B', 'end'), title: spec.to.label, alt: spec.to.label }).addTo(map);
    map.on('click', () => map.scrollWheelZoom.enable());
    map.on('mouseout', () => map.scrollWheelZoom.disable());

    let shown = null;
    const show = (o) => {
      shown = o;
      routes.clearLayers();
      const drawn = lines(spec, o);
      if (!drawn.length) {
        // No geometry: a dashed line still says where the trip goes.
        L.polyline([a, b], { color: accent, weight: 3, opacity: 0.7, dashArray: '2 8' }).addTo(routes);
      }
      for (const line of drawn) {
        const c = line.walk ? '#5b615f' : line.color || accent;
        // A white casing under each line keeps it legible on any tile.
        L.polyline(line.points, { color: '#fff', weight: line.walk ? 6 : 8, opacity: 0.9 }).addTo(routes);
        L.polyline(line.points, { color: c, weight: line.walk ? 3 : 5, opacity: 1, dashArray: line.walk ? '1 7' : null, lineCap: 'round' }).addTo(routes);
      }
      const all = [a, b, ...drawn.flatMap((l) => l.points)];
      // Room above for the pins and on the left for the zoom buttons.
      if (canvas.clientWidth && canvas.clientHeight) {
        map.fitBounds(L.latLngBounds(all), { paddingTopLeft: [56, 48], paddingBottomRight: [28, 24], maxZoom: 16 });
      }
    };
    // The card may be built before it is on the page (and the desk moves it), so the view is fitted
    // when the map first has a size, and the map is told whenever that size changes.
    let fitted = false;
    new ResizeObserver(() => {
      if (!canvas.clientWidth || !canvas.clientHeight) return;
      map.invalidateSize();
      if (!fitted && shown) { fitted = true; show(shown); }
    }).observe(canvas);
    return show;
  }

  // -- the card ---------------------------------------------------------------------------------

  /** The chosen option's steps: for transit each leg, otherwise one line with the totals. */
  function steps(spec, o) {
    const list = el('ol', 'cedar-trip-steps');
    const step = (kind, lineEl, main, sub, at) => {
      const li = el('li', `cedar-trip-step ${kind}`);
      li.append(el('span', 'cedar-trip-time', at ? clock(spec, at) : ''));
      const dot = el('span', 'cedar-trip-dot');
      li.append(dot);
      const body = el('div', 'cedar-trip-step-body');
      const head = el('div', 'cedar-trip-step-head');
      if (lineEl) head.append(lineEl);
      head.append(el('span', '', main));
      body.append(head);
      if (sub) body.append(el('div', 'cedar-trip-step-sub', sub));
      li.append(body);
      return li;
    };
    if (o.mode !== 'transit' || !o.legs.length) {
      list.append(step(o.mode, null, tr(GO_TO[o.mode] || 'transit.goTo.other', { place: spec.to.label }), [duration(o.minutes), distance(o), o.note].filter(Boolean).join(' · '), o.depart));
    } else {
      o.legs.forEach((l, i) => {
        const to = l.to && l.to !== 'END' ? l.to : spec.to.label;
        if (l.kind === 'walk') {
          const far = l.meters !== null ? ` · ${meters(l.meters)}` : '';
          list.append(step('walk', null, tr('transit.goTo.walk', { place: to }), `${duration(l.minutes)}${far}`, l.depart));
          return;
        }
        const from = l.from && l.from !== 'START' ? l.from : spec.from.label;
        const kind = tr(KIND_LABEL[l.kind]);
        const lineEl = badge(l);
        const li = step('ride', lineEl, l.headsign ? tr('transit.towards', { line: kind, headsign: l.headsign }) : kind,
          [`${from} → ${to}`, l.stops ? tr('transit.stops', { count: l.stops }) : '', duration(l.minutes), l.agency].filter(Boolean).join(' · '),
          l.depart);
        if (l.color) li.style.setProperty('--leg', l.color);
        list.append(li);
        if (i === o.legs.length - 1 && l.arrive) list.append(step('end', null, tr('transit.arriveAt', { place: to }), '', l.arrive));
      });
    }
    const last = o.legs[o.legs.length - 1];
    if ((o.mode !== 'transit' || last?.kind === 'walk') && o.arrive) list.append(step('end', null, tr('transit.arriveAt', { place: spec.to.label }), '', o.arrive));
    return list;
  }

  function optionRow(spec, o, fastest, select) {
    const row = el('button', `cedar-trip-option mode-${o.mode}`);
    row.type = 'button';
    const ico = el('span', 'cedar-trip-mode');
    ico.append(icon(o.mode));
    const main = el('span', 'cedar-trip-option-main');
    const name = el('span', 'cedar-trip-option-name');
    name.append(el('span', '', tr(MODE_LABEL[o.mode])));
    if (o === spec.recommended) name.append(el('span', 'cedar-trip-tag rec', tr('transit.recommended')));
    if (o === fastest && o !== spec.recommended) name.append(el('span', 'cedar-trip-tag', tr('transit.fastest')));
    main.append(name);
    if (o.mode === 'transit' && o.legs.some((l) => l.kind !== 'walk')) {
      const chain = el('span', 'cedar-trip-chain');
      o.legs.filter((l) => l.kind !== 'walk').slice(0, 5).forEach((l, i) => {
        if (i) chain.append(el('span', 'cedar-trip-chev', '›'));
        chain.append(badge(l));
      });
      main.append(chain);
    }
    const f = facts(spec, o);
    if (f) main.append(el('span', 'cedar-trip-facts', f));
    row.append(ico, main, el('span', 'cedar-trip-duration', duration(o.minutes)));
    row.addEventListener('click', () => select(o));
    return row;
  }

  /** The card for `spec`. */
  function element(spec) {
    const card = el('div', 'cedar-trip');
    card.setAttribute('role', 'group');
    const route = `${spec.from.label} → ${spec.to.label}`;
    card.setAttribute('aria-label', spec.title || tr('transit.aria', { from: spec.from.label, to: spec.to.label }));

    const head = el('div', 'cedar-trip-head');
    head.append(el('div', 'cedar-trip-title', spec.title || route));
    const when = spec.arriveBy ? tr('transit.arriveBy', { time: clock(spec, spec.arriveBy, { weekday: 'short' }) })
      : spec.departAt ? tr('transit.leave', { time: clock(spec, spec.departAt, { weekday: 'short' }) }) : tr('transit.leavingNow');
    head.append(el('div', 'cedar-trip-sub', spec.title ? `${route} · ${when}` : when));
    card.append(head);

    if (spec.recommended) {
      const rec = el('div', 'cedar-trip-rec');
      const ico = el('span', 'cedar-trip-mode');
      ico.append(icon(spec.recommended.mode));
      const text = el('div', '');
      text.append(el('strong', '', tr(TAKE[spec.recommended.mode], { duration: duration(spec.recommended.minutes) })));
      if (spec.reason) text.append(el('div', 'cedar-trip-reason', spec.reason));
      rec.append(ico, text);
      card.append(rec);
    }

    const frame = el('div', 'cedar-map-frame cedar-trip-frame');
    const canvas = el('div', 'cedar-map-canvas');
    const status = el('div', 'cedar-map-status', tr('map.loading'));
    frame.append(canvas, status);
    const note = el('div', 'cedar-map-note');
    note.hidden = true;
    card.append(frame, note);

    const fastest = spec.options.reduce((best, o) => (o.minutes < best.minutes ? o : best));
    const list = el('div', 'cedar-trip-options');
    list.setAttribute('role', 'list');
    const detail = el('div', 'cedar-trip-detail');
    card.append(list, detail);

    let showOnMap = null;
    let current = null;
    const rows = new Map();
    const select = (o) => {
      current = o;
      for (const [opt, row] of rows) row.setAttribute('aria-pressed', String(opt === o));
      detail.replaceChildren(steps(spec, o));
      showOnMap?.(o);
    };
    for (const o of spec.options) {
      const row = optionRow(spec, o, fastest, select);
      rows.set(o, row);
      list.append(row);
    }
    select(spec.recommended || spec.options[0]);

    const foot = el('div', 'cedar-trip-foot');
    for (const u of spec.unavailable) {
      foot.append(el('div', '', tr('transit.unavailable', { mode: tr(MODE_LABEL[u.mode]), reason: u.reason || tr('transit.notAvailable') })));
    }
    if (spec.attribution) foot.append(el('div', 'cedar-trip-attr', spec.attribution));
    if (foot.childElementCount) card.append(foot);

    cedarMap.loadLeaflet()
      .then((L) => {
        status.remove();
        showOnMap = draw(L, canvas, spec, () => {
          note.textContent = tr('transit.tilesFailed');
          note.hidden = false;
        });
        showOnMap(current);
      })
      .catch((e) => {
        status.textContent = e?.message || tr('map.drawFailed');
        status.classList.add('failed');
      });
    return card;
  }

  return { parse, element };
})();
