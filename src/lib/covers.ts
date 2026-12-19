// Folder artwork loader. Rust returns raw image bytes (ArrayBuffer); we turn
// them into blob: URLs and cache them for the app lifetime.
import { api } from "./ipc/api";

const urls = new Map<string, string | null>();
const pending = new Map<string, Promise<string | null>>();

function mimeType(path: string): string {
  const lower = path.toLowerCase();
  if (lower.endsWith(".png")) return "image/png";
  if (lower.endsWith(".webp")) return "image/webp";
  if (lower.endsWith(".gif")) return "image/gif";
  if (lower.endsWith(".bmp")) return "image/bmp";
  return "image/jpeg";
}

/** Returns cached URL, cached miss (null), or undefined when never loaded. */
export function getCachedCover(path: string): string | null | undefined {
  return urls.get(path);
}

/** Drops a cached cover (and revokes its Blob URL) so it reloads from disk. */
export function invalidateCover(path: string) {
  const url = urls.get(path);
  if (url) {
    try {
      URL.revokeObjectURL(url);
    } catch {
      // Best-effort cleanup.
    }
  }
  urls.delete(path);
  pending.delete(path);
}

export function loadCover(path: string): Promise<string | null> {
  if (urls.has(path)) return Promise.resolve(urls.get(path) ?? null);
  const inFlight = pending.get(path);
  if (inFlight) return inFlight;

  const promise = (async (): Promise<string | null> => {
    try {
      const raw = await api.readCover(path);
      const bytes =
        raw instanceof ArrayBuffer ? new Uint8Array(raw) : Uint8Array.from(raw);
      if (bytes.byteLength === 0) {
        urls.set(path, null);
        return null;
      }
      const buffer = bytes.buffer.slice(
        bytes.byteOffset,
        bytes.byteOffset + bytes.byteLength,
      ) as ArrayBuffer;
      const url = URL.createObjectURL(new Blob([buffer], { type: mimeType(path) }));
      urls.set(path, url);
      return url;
    } catch {
      urls.set(path, null);
      return null;
    } finally {
      pending.delete(path);
    }
  })();

  pending.set(path, promise);
  return promise;
}
