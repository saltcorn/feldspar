// Live tiles (TODO-web-analytics WA6.2): a stream watched, so that the tiles
// that follow it are drawn again when an element arrives.

/** The shortest time between two redraws. */
export const REDRAW_MS = 5000;
/** How long after a lost connection to connect again. */
const RECONNECT_MS = 30000;

/** Calls `redraw` at once, and then at most every `REDRAW_MS` however often
 * it is asked, always once after the last ask. */
export function throttled(redraw: () => void, every = REDRAW_MS): { ask: () => void; stop: () => void } {
  let timer: ReturnType<typeof setTimeout> | null = null;
  let again = false;
  const tick = () => {
    timer = null;
    if (again) ask();
  };
  const ask = () => {
    if (timer !== null) {
      again = true;
      return;
    }
    again = false;
    redraw();
    timer = setTimeout(tick, every);
  };
  return {
    ask,
    stop: () => {
      if (timer !== null) clearTimeout(timer);
      timer = null;
      again = false;
    },
  };
}

/** Where a stream is observed. */
export function observeUrl(stream: string, at: { protocol: string; host: string }): string {
  return `${at.protocol === "https:" ? "wss" : "ws"}://${at.host}/api/streams/${encodeURIComponent(stream)}/observe`;
}

/** Watch `stream`, asking for a redraw as its elements arrive. A stream that
 * cannot be watched is tried again later: the dashboard's timer still draws. */
export function followStream(stream: string, redraw: () => void): () => void {
  const redraws = throttled(redraw);
  let socket: WebSocket | null = null;
  let retry: ReturnType<typeof setTimeout> | null = null;
  let stopped = false;
  const connect = () => {
    if (stopped) return;
    socket = new WebSocket(observeUrl(stream, window.location));
    socket.onmessage = (e) => {
      try {
        if (JSON.parse(String(e.data)).type === "element") redraws.ask();
      } catch {
        // Not a frame of ours.
      }
    };
    socket.onclose = () => {
      if (!stopped) retry = setTimeout(connect, RECONNECT_MS);
    };
  };
  connect();
  return () => {
    stopped = true;
    if (retry !== null) clearTimeout(retry);
    redraws.stop();
    socket?.close();
  };
}
