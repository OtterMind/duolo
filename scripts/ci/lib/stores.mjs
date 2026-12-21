// What the store scripts share: signed tokens for App Store Connect and Google Play, and the release notes.

import { createPrivateKey, sign } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

const b64url = (data) => Buffer.from(data).toString("base64url");

/** A JWT signed with `key` (PEM) by `alg` (ES256 or RS256). */
export function jwt(header, claims, key) {
  const input = `${b64url(JSON.stringify(header))}.${b64url(JSON.stringify(claims))}`;
  const pem = createPrivateKey(key);
  const signature =
    header.alg === "ES256"
      ? sign("sha256", Buffer.from(input), { key: pem, dsaEncoding: "ieee-p1363" })
      : sign("sha256", Buffer.from(input), pem);
  return `${input}.${b64url(signature)}`;
}

/** The folder of the release notes in the stores: one file per store locale (en-US.txt, zh-Hans.txt). */
export const NOTES_DIR = "mobile/store/whats-new";

/** The release notes by locale, read from `dir`; en-US is required. */
export function readNotes(dir = NOTES_DIR) {
  const notes = {};
  for (const locale of ["en-US", "zh-Hans"]) {
    const file = join(dir, `${locale}.txt`);
    if (existsSync(file)) notes[locale] = readFileSync(file, "utf8").trim();
  }
  if (!notes["en-US"]) throw new Error(`No release notes in ${join(dir, "en-US.txt")}`);
  return notes;
}

/** The notes for a store locale: its own, the same language's, or English. */
export function notesFor(notes, locale) {
  if (notes[locale]) return notes[locale];
  const language = locale.split("-")[0];
  const same = Object.keys(notes).find((l) => l.split("-")[0] === language);
  return notes[same] ?? notes["en-US"];
}

export const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** Reads an environment variable that must be set. */
export function env(name) {
  const value = process.env[name];
  if (!value) throw new Error(`${name} is not set`);
  return value;
}
