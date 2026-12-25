// Pack a directory into an installable client module:
//   node scripts/build-module.mjs <directory> <output.nsp>
// The directory holds module.json and the pages; see docs/client-modules.md.
// The same input gives the same file, byte for byte.
import { createHash } from "node:crypto";
import { readdir, readFile, writeFile } from "node:fs/promises";
import { extname, join, relative, sep } from "node:path";
import { crc32, zstdCompressSync } from "node:zlib";

const types = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".webp": "image/webp",
  ".woff2": "font/woff2",
  ".wasm": "application/wasm",
};
const sha256 = (bytes) => createHash("sha256").update(bytes).digest();

const [directory, output] = process.argv.slice(2);
if (!directory || !output) {
  console.error("usage: node scripts/build-module.mjs <directory> <output.nsp>");
  process.exit(2);
}

const manifest = JSON.parse(await readFile(join(directory, "module.json"), "utf8"));
const files = (await readdir(directory, { recursive: true, withFileTypes: true }))
  .filter((entry) => entry.isFile())
  .map((entry) => join(entry.parentPath, entry.name))
  .map((path) => ({ path, url: `/${relative(directory, path).split(sep).map(encodeURIComponent).join("/")}` }))
  // Hidden files are the author's, not the module's.
  .filter(({ url }) => url !== "/module.json" && !url.includes("/."))
  .sort((a, b) => (a.url < b.url ? -1 : 1));
if (!files.some(({ url }) => url === manifest.entry)) {
  console.error(`module.json: entry ${manifest.entry} is not in ${directory}`);
  process.exit(1);
}

const HEADER = 32;
const blobs = [];
const entries = [];
const data = [];
let offset = HEADER;
for (const [id, { path, url }] of files.entries()) {
  const bytes = await readFile(path);
  blobs.push({
    id,
    offset,
    stored_len: bytes.length,
    encoded_len: bytes.length,
    raw_len: bytes.length,
    compression: "none",
    chunk_size: 0,
    sha256: sha256(bytes).toString("hex"),
  });
  entries.push({
    url,
    blob_id: id,
    mime: types[extname(path).toLowerCase()] ?? "application/octet-stream",
    type: "asset",
    layer: "content",
  });
  data.push(bytes);
  offset += bytes.length;
}

const index = zstdCompressSync(
  Buffer.from(JSON.stringify({ client_module: { format: 1, ...manifest }, blobs, entries })),
);
const header = Buffer.alloc(HEADER);
header.write("NSP2", 0, "latin1");
header.writeUInt16LE(2, 4);
sha256(index).copy(header, 8, 0, 16);

const footer = Buffer.alloc(72);
footer.writeBigUInt64LE(BigInt(offset), 0);
footer.writeBigUInt64LE(BigInt(index.length), 8);
footer.writeUInt16LE(2, 30);
sha256(index).copy(footer, 32);
footer.writeUInt32LE(crc32(footer.subarray(0, 64)), 64);
footer.write("NSP!", 68, "latin1");

await writeFile(output, Buffer.concat([header, ...data, index, footer]));
console.log(`${output}: ${manifest.id} ${manifest.version}, ${files.length} files`);
