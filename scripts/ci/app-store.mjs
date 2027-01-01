#!/usr/bin/env node
// Submits an iPhone version for App Store review (docs/release.md).
//
//   node scripts/ci/app-store.mjs <version>
//       Once the release is published (release-published.yml): waits for the build of <version> (uploaded to
//       TestFlight by release.yml) to finish processing, makes the App Store version (or takes the one there), gives
//       it that build and the release notes in mobile/store/whats-new/, and submits it for review. The review
//       details (sign-in, notes, contact) carry over from the version before, as App Store Connect copies them;
//       they are copied here when it didn't. Running it again picks up where it stopped; a version already
//       submitted, in review or out is left alone.
//
// Needs APPLE_API_KEY_ID, APPLE_API_ISSUER and APPLE_API_KEY_P8 (the key's contents), an App Manager key.

import { fileURLToPath } from "node:url";
import { env, jwt, notesFor, readNotes, sleep } from "./lib/stores.mjs";

const BUNDLE_ID = "io.duolo.app";
/** How long to wait for the build to be uploaded and processed. */
const BUILD_WAIT_MS = 90 * 60 * 1000;
const POLL_MS = 60 * 1000;
/** States where the version is past submitting: nothing to do. */
const SUBMITTED = new Set([
  "WAITING_FOR_REVIEW",
  "IN_REVIEW",
  "PENDING_DEVELOPER_RELEASE",
  "PENDING_APPLE_RELEASE",
  "PROCESSING_FOR_APP_STORE",
  "READY_FOR_DISTRIBUTION",
  "READY_FOR_SALE",
]);

let token = null;
let tokenAt = 0;

function bearer() {
  // Tokens last at most 20 minutes; a new one every 10. Dated a minute back: Apple refuses one from the future, which
  // is what a clock two seconds fast makes.
  if (!token || Date.now() - tokenAt > 10 * 60 * 1000) {
    const now = Math.floor(Date.now() / 1000);
    const key = env("APPLE_API_KEY_P8");
    token = jwt(
      { alg: "ES256", kid: env("APPLE_API_KEY_ID"), typ: "JWT" },
      { iss: env("APPLE_API_ISSUER"), iat: now - 60, exp: now + 1080, aud: "appstoreconnect-v1" },
      key,
    );
    tokenAt = Date.now();
  }
  return token;
}

export async function api(method, path, body) {
  const response = await fetch(`https://api.appstoreconnect.apple.com${path}`, {
    method,
    headers: { Authorization: `Bearer ${bearer()}`, "Content-Type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await response.text();
  if (!response.ok) throw new Error(`${method} ${path}: HTTP ${response.status} ${text.slice(0, 800)}`);
  return text ? JSON.parse(text) : {};
}

export const rel = (type, id) => ({ data: { type, id } });

export async function appId() {
  const found = await api("GET", `/v1/apps?filter[bundleId]=${BUNDLE_ID}&limit=1`);
  if (!found.data.length) throw new Error(`No app ${BUNDLE_ID}`);
  return found.data[0].id;
}

/** The build of `version`, once processed. */
async function waitForBuild(app, version) {
  const deadline = Date.now() + BUILD_WAIT_MS;
  for (;;) {
    const found = await api(
      "GET",
      `/v1/builds?filter[app]=${app}&filter[preReleaseVersion.version]=${encodeURIComponent(version)}` +
        `&sort=-uploadedDate&limit=1&fields[builds]=version,processingState`,
    );
    const build = found.data[0];
    const state = build?.attributes.processingState;
    if (state === "VALID") return build;
    if (state === "FAILED" || state === "INVALID") throw new Error(`Build ${build.attributes.version} is ${state}`);
    if (Date.now() > deadline) throw new Error(`No processed build of ${version} after ${BUILD_WAIT_MS / 60000} minutes`);
    console.log(build ? `Build ${build.attributes.version}: ${state}, waiting` : `No build of ${version} yet, waiting`);
    await sleep(POLL_MS);
  }
}

/** States of a version not out yet that can still be changed: only one such version can be there at a time. */
export const EDITABLE = ["PREPARE_FOR_SUBMISSION", "DEVELOPER_REJECTED", "REJECTED", "METADATA_REJECTED", "INVALID_BINARY"];

/** The App Store version `version`: the one there, else one not out yet renamed to it (one withdrawn from review), else
 * a new one. */
async function storeVersion(app, version) {
  const found = await api(
    "GET",
    `/v1/apps/${app}/appStoreVersions?filter[versionString]=${encodeURIComponent(version)}&filter[platform]=IOS`,
  );
  if (found.data.length) return found.data[0];
  const editable = await api(
    "GET",
    `/v1/apps/${app}/appStoreVersions?filter[appStoreState]=${EDITABLE.join(",")}&filter[platform]=IOS&limit=1`,
  );
  if (editable.data.length) {
    const old = editable.data[0];
    console.log(`Renaming App Store version ${old.attributes.versionString} to ${version}`);
    const renamed = await api("PATCH", `/v1/appStoreVersions/${old.id}`, {
      data: { type: "appStoreVersions", id: old.id, attributes: { versionString: version } },
    });
    return renamed.data;
  }
  console.log(`Making App Store version ${version}`);
  const made = await api("POST", "/v1/appStoreVersions", {
    data: {
      type: "appStoreVersions",
      attributes: { platform: "IOS", versionString: version },
      relationships: { app: rel("apps", app) },
    },
  });
  return made.data;
}

async function setNotes(versionId, notes) {
  const found = await api("GET", `/v1/appStoreVersions/${versionId}/appStoreVersionLocalizations`);
  for (const localization of found.data) {
    const whatsNew = notesFor(notes, localization.attributes.locale);
    await api("PATCH", `/v1/appStoreVersionLocalizations/${localization.id}`, {
      data: { type: "appStoreVersionLocalizations", id: localization.id, attributes: { whatsNew } },
    });
    console.log(`Release notes for ${localization.attributes.locale}`);
  }
}

/** The review details from the last version that has them, when this one has none. */
async function ensureReviewDetail(app, versionId) {
  const own = await api("GET", `/v1/appStoreVersions/${versionId}/appStoreReviewDetail`).catch(() => ({ data: null }));
  if (own.data) return;
  const versions = await api("GET", `/v1/apps/${app}/appStoreVersions?filter[platform]=IOS&limit=10`);
  for (const version of versions.data) {
    if (version.id === versionId) continue;
    const detail = await api("GET", `/v1/appStoreVersions/${version.id}/appStoreReviewDetail`).catch(() => null);
    if (!detail?.data) continue;
    const { attributes } = detail.data;
    const copied = Object.fromEntries(Object.entries(attributes).filter(([, value]) => value !== null));
    await api("POST", "/v1/appStoreReviewDetails", {
      data: {
        type: "appStoreReviewDetails",
        attributes: copied,
        relationships: { appStoreVersion: rel("appStoreVersions", versionId) },
      },
    });
    console.log(`Review details copied from ${version.attributes.versionString}`);
    return;
  }
  throw new Error("No review details to copy: fill them in App Store Connect once");
}

async function submit(app, versionId) {
  const open = await api("GET", `/v1/reviewSubmissions?filter[app]=${app}&filter[platform]=IOS&filter[state]=READY_FOR_REVIEW`);
  const submission =
    open.data[0] ??
    (
      await api("POST", "/v1/reviewSubmissions", {
        data: { type: "reviewSubmissions", attributes: { platform: "IOS" }, relationships: { app: rel("apps", app) } },
      })
    ).data;
  const items = await api("GET", `/v1/reviewSubmissions/${submission.id}/items?include=appStoreVersion`);
  const has = items.data.some((item) => item.relationships?.appStoreVersion?.data?.id === versionId);
  if (!has) {
    await api("POST", "/v1/reviewSubmissionItems", {
      data: {
        type: "reviewSubmissionItems",
        relationships: {
          reviewSubmission: rel("reviewSubmissions", submission.id),
          appStoreVersion: rel("appStoreVersions", versionId),
        },
      },
    });
  }
  await api("PATCH", `/v1/reviewSubmissions/${submission.id}`, {
    data: { type: "reviewSubmissions", id: submission.id, attributes: { submitted: true } },
  });
}

export async function main(version) {
  if (!/^\d+\.\d+\.\d+$/.test(version ?? "")) throw new Error("Usage: app-store.mjs <version, e.g. 0.2.45>");
  const notes = readNotes();
  const app = await appId();
  const existing = await storeVersion(app, version);
  if (SUBMITTED.has(existing.attributes.appStoreState)) {
    console.log(`${version} is ${existing.attributes.appStoreState} already`);
    return;
  }
  const build = await waitForBuild(app, version);
  console.log(`Build ${build.attributes.version} is processed`);
  await api("PATCH", `/v1/appStoreVersions/${existing.id}/relationships/build`, rel("builds", build.id));
  await setNotes(existing.id, notes);
  await ensureReviewDetail(app, existing.id);
  await submit(app, existing.id);
  console.log(`Submitted ${version} (build ${build.attributes.version}) for App Store review`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  main(process.argv[2]).catch((error) => {
    console.error(error.message);
    process.exit(1);
  });
}
