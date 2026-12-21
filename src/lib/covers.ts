// Folder artwork loader. Rust returns image bytes (ArrayBuffer, downscaled
// JPEG thumbnails for large rasters); we turn them into blob: URLs and keep a
// bounded LRU cache so artwork does not grow the WebView memory forever.
import { api } from "./ipc/api";

export const COVER_THUMB_MAX_SIDE = 512;
/** Maximum cached cover URLs (decoded bitmaps are ~512×512×4 bytes each). */
const MAX_CACHED_COVERS = 256;
const MAX_CACHED_BYTES = 32 * 1024 * 1024;
/** Cached "no artwork" misses; tiny, but still bounded. */
const MAX_CACHED_MISSES = 512;

interface CoverEntry {
  /** blob: URL, or null when the cover is missing / failed to load. */
  url: string | null;
  /** Transferred byte size, used for the cache byte budget. */
  bytes: number;
  /** Number of mounted components currently displaying this cover. */
  refs: number;
  /** False while the first load is still in flight. */
  known: boolean;
  pending: Promise<string | null> | null;
}

const cache = new Map<string, CoverEntry>();

function touch(path: string, entry: CoverEntry) {
  cache.delete(path);
  cache.set(path, entry);
}

function revoke(url: string) {
  try {
    URL.revokeObjectURL(url);
  } catch {
    // Best-effort cleanup.
  }
}

function sniffMime(bytes: Uint8Array): string {
  if (bytes.length >= 3 && bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) {
    return "image/jpeg";
  }
  if (
    bytes.length >= 8 &&
    bytes[0] === 0x89 &&
    bytes[1] === 0x50 &&
    bytes[2] === 0x4e &&
    bytes[3] === 0x47
  ) {
    return "image/png";
  }
  if (bytes.length >= 4 && bytes[0] === 0x47 && bytes[1] === 0x49 && bytes[2] === 0x46) {
    return "image/gif";
  }
  if (
    bytes.length >= 12 &&
    bytes[0] === 0x52 &&
    bytes[1] === 0x49 &&
    bytes[2] === 0x46 &&
    bytes[3] === 0x46 &&
    bytes[8] === 0x57 &&
    bytes[9] === 0x45 &&
    bytes[10] === 0x42 &&
    bytes[11] === 0x50
  ) {
    return "image/webp";
  }
  if (bytes.length >= 2 && bytes[0] === 0x42 && bytes[1] === 0x4d) {
    return "image/bmp";
  }
  const head = new TextDecoder()
    .decode(bytes.subarray(0, Math.min(bytes.length, 256)))
    .trimStart();
  if (head.startsWith("<svg") || head.startsWith("<?xml")) return "image/svg+xml";
  return "image/jpeg";
}

/** Evicts least-recently-used covers that no mounted component is showing. */
function evict() {
  let covers = 0;
  let bytes = 0;
  let misses = 0;
  for (const entry of cache.values()) {
    if (!entry.known) continue;
    if (entry.url) {
      covers++;
      bytes += entry.bytes;
    } else {
      misses++;
    }
  }
  for (const [path, entry] of cache) {
    if (covers <= MAX_CACHED_COVERS && bytes <= MAX_CACHED_BYTES && misses <= MAX_CACHED_MISSES) {
      break;
    }
    if (!entry.known || entry.refs > 0) continue;
    cache.delete(path);
    if (entry.url) {
      covers--;
      bytes -= entry.bytes;
      revoke(entry.url);
    } else {
      misses--;
    }
  }
}

/** Returns cached URL, cached miss (null), or undefined when not loaded yet. */
export function getCachedCover(path: string): string | null | undefined {
  const entry = cache.get(path);
  if (!entry || !entry.known) return undefined;
  touch(path, entry);
  return entry.url;
}

/** Marks a cover as in use by a mounted component so it cannot be evicted. */
export function retainCover(path: string) {
  let entry = cache.get(path);
  if (!entry) {
    entry = { url: null, bytes: 0, refs: 0, known: false, pending: null };
  }
  entry.refs++;
  touch(path, entry);
}

/** Releases a component's claim; the entry becomes evictable again. */
export function releaseCover(path: string) {
  const entry = cache.get(path);
  if (!entry) return;
  if (entry.refs > 0) entry.refs--;
  touch(path, entry);
  evict();
}

/** Drops a cached cover (and revokes its Blob URL) so it reloads from disk. */
export function invalidateCover(path: string) {
  const entry = cache.get(path);
  if (!entry) return;
  cache.delete(path);
  if (entry.url) revoke(entry.url);
}

export function loadCover(path: string): Promise<string | null> {
  let entry = cache.get(path);
  if (entry) {
    touch(path, entry);
    if (entry.known) return Promise.resolve(entry.url);
    if (entry.pending) return entry.pending;
  } else {
    entry = { url: null, bytes: 0, refs: 0, known: false, pending: null };
    cache.set(path, entry);
  }

  const current = entry;
  const promise = (async (): Promise<string | null> => {
    try {
      const raw = await api.readCoverThumb(path, COVER_THUMB_MAX_SIDE);
      const bytes = raw instanceof ArrayBuffer ? new Uint8Array(raw) : Uint8Array.from(raw);
      // Invalidated or replaced while loading: discard the stale result.
      if (cache.get(path) !== current) return null;
      if (bytes.byteLength === 0) {
        current.url = null;
        current.known = true;
        current.pending = null;
        evict();
        return null;
      }
      const buffer = bytes.buffer.slice(
        bytes.byteOffset,
        bytes.byteOffset + bytes.byteLength,
      ) as ArrayBuffer;
      const url = URL.createObjectURL(new Blob([buffer], { type: sniffMime(bytes) }));
      current.url = url;
      current.bytes = bytes.byteLength;
      current.known = true;
      current.pending = null;
      evict();
      return url;
    } catch {
      if (cache.get(path) === current) {
        current.url = null;
        current.known = true;
        current.pending = null;
        evict();
      }
      return null;
    }
  })();

  current.pending = promise;
  return promise;
}
