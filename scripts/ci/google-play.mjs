#!/usr/bin/env node
// Sends an Android version to Google Play's production track for review (docs/release.md).
//
//   node scripts/ci/google-play.mjs <app.aab> <version>
//       Once the release is published (release-published.yml), with the aab release.yml built for the tag: uploads
//       it, puts it on the production track as <version> with the release notes in mobile/store/whats-new/, and
//       commits the edit, which sends it for review (rolled out to everyone once approved). A bundle Google Play
//       has already (the same versionCode) is not uploaded again, so running it again finishes a run that failed
//       after uploading.
//
// Needs GOOGLE_PLAY_SERVICE_ACCOUNT: the service account's JSON key, with release rights on the app.

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { env, jwt, notesFor, readNotes } from "./lib/stores.mjs";

const PACKAGE = "io.duolo.app";
const API = `https://androidpublisher.googleapis.com/androidpublisher/v3/applications/${PACKAGE}`;
const UPLOAD = `https://androidpublisher.googleapis.com/upload/androidpublisher/v3/applications/${PACKAGE}`;
/** The languages of the store listing, and the notes for each (Google Play allows 500 characters). */
const LANGUAGES = ["en-US", "zh-CN"];
const NOTES_MAX = 500;

async function accessToken() {
  const account = JSON.parse(env("GOOGLE_PLAY_SERVICE_ACCOUNT"));
  const now = Math.floor(Date.now() / 1000);
  const assertion = jwt(
    { alg: "RS256", typ: "JWT" },
    {
      iss: account.client_email,
      scope: "https://www.googleapis.com/auth/androidpublisher",
      aud: account.token_uri,
      iat: now,
      exp: now + 3600,
    },
    account.private_key,
  );
  const response = await fetch(account.token_uri, {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ grant_type: "urn:ietf:params:oauth:grant-type:jwt-bearer", assertion }),
  });
  if (!response.ok) throw new Error(`Google sign-in: HTTP ${response.status} ${await response.text()}`);
  return (await response.json()).access_token;
}

export async function main(aab, version) {
  if (!aab || !version) throw new Error("Usage: google-play.mjs <app.aab> <version>");
  const notes = readNotes();
  const token = await accessToken();
  const call = async (method, url, body, type = "application/json") => {
    const response = await fetch(url, {
      method,
      headers: { Authorization: `Bearer ${token}`, "Content-Type": type },
      body: body === undefined ? undefined : type === "application/json" ? JSON.stringify(body) : body,
    });
    const text = await response.text();
    if (!response.ok) throw new Error(`${method} ${url.replace(/^.*\/v3\//, "")}: HTTP ${response.status} ${text.slice(0, 800)}`);
    return text ? JSON.parse(text) : {};
  };
  const edit = await call("POST", `${API}/edits`, {});
  let versionCode;
  try {
    const uploaded = await call(
      "POST",
      `${UPLOAD}/edits/${edit.id}/bundles?uploadType=media`,
      readFileSync(aab),
      "application/octet-stream",
    );
    versionCode = uploaded.versionCode;
    console.log(`Uploaded ${aab} as versionCode ${versionCode}`);
  } catch (error) {
    // Uploaded by an earlier run: take it from the bundles Google Play has.
    if (!/apkUpgradeVersionConflict|already been used|APK_VERSION_CODE/i.test(error.message)) throw error;
    const bundles = await call("GET", `${API}/edits/${edit.id}/bundles`);
    versionCode = Math.max(...(bundles.bundles ?? []).map((b) => b.versionCode));
    console.log(`Already uploaded: versionCode ${versionCode}`);
  }
  const releaseNotes = LANGUAGES.map((language) => ({
    language,
    text: notesFor(notes, language === "zh-CN" ? "zh-Hans" : language).slice(0, NOTES_MAX),
  }));
  await call("PUT", `${API}/edits/${edit.id}/tracks/production`, {
    track: "production",
    releases: [{ name: version, versionCodes: [String(versionCode)], status: "completed", releaseNotes }],
  });
  await call("POST", `${API}/edits/${edit.id}:commit`);
  console.log(`Sent ${version} (versionCode ${versionCode}) to Google Play production for review`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  main(process.argv[2], process.argv[3]).catch((error) => {
    console.error(error.message);
    process.exit(1);
  });
}
