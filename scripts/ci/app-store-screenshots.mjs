#!/usr/bin/env node
// Puts the App Store pictures (mobile/store/screenshots/render.mjs) on the iOS version being prepared.
//
//   node scripts/ci/app-store-screenshots.mjs            shows the version and the pictures it has; changes nothing
//   node scripts/ci/app-store-screenshots.mjs --apply    replaces them with the ones in mobile/store/screenshots/out/
//
// Only a version not submitted yet can be changed, and this neither makes nor submits one. The pictures taken off are
// saved to mobile/store/screenshots/out/replaced/ first. Running it again replaces everything again.
//
// Needs APPLE_API_KEY_ID, APPLE_API_ISSUER and APPLE_API_KEY_P8 (the key's contents), an App Manager key.

import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { EDITABLE, api, appId, rel } from "./app-store.mjs";
import { sleep } from "./lib/stores.mjs";

const OUT = join(dirname(fileURLToPath(import.meta.url)), "../../mobile/store/screenshots/out");
const LOCALES = ["en-US", "zh-Hans"];
/** Apple's names for the 6.9" iPhone, the 6.3" one and the 13" iPad: the sizes the smaller devices are scaled from. Its
 * API has none for iPhone Duo (4.6.1): those pictures are put on by hand in App Store Connect (docs/release.md). */
const DISPLAYS = { iphone: "APP_IPHONE_67", "iphone-medium": "APP_IPHONE_61", ipad: "APP_IPAD_PRO_3GEN_129" };
/** The most pictures Apple takes for one device and language. */
const MOST = 10;
const PROCESS_WAIT_MS = 10 * 60 * 1000;

/** The rendered pictures, in the order of their numbers. */
function pictures(locale, device) {
  const dir = join(OUT, locale, device);
  const files = readdirSync(dir).filter((name) => name.endsWith(".png")).sort();
  if (!files.length || files.length > MOST) throw new Error(`${dir} has ${files.length} pictures, needs 1 to ${MOST}`);
  return files.map((name) => ({ name, data: readFileSync(join(dir, name)) }));
}

const shotsOf = async (set) => (await api("GET", `/v1/appScreenshotSets/${set.id}/appScreenshots?limit=50`)).data;

async function save(shot, dir) {
  const { imageAsset, fileName } = shot.attributes;
  if (!imageAsset?.templateUrl) return console.log(`  ${fileName} has no picture to save`);
  const url = imageAsset.templateUrl
    .replace("{w}", imageAsset.width)
    .replace("{h}", imageAsset.height)
    .replace("{f}", "png");
  const response = await fetch(url);
  if (!response.ok) throw new Error(`Saving ${fileName}: HTTP ${response.status}`);
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, `${shot.id}-${fileName.replace(/[^\w.-]/g, "_")}.png`), Buffer.from(await response.arrayBuffer()));
}

async function upload(setId, { name, data }) {
  const made = await api("POST", "/v1/appScreenshots", {
    data: {
      type: "appScreenshots",
      attributes: { fileName: name, fileSize: data.length },
      relationships: { appScreenshotSet: rel("appScreenshotSets", setId) },
    },
  });
  const { id, attributes } = made.data;
  for (const part of attributes.uploadOperations) {
    const response = await fetch(part.url, {
      method: part.method,
      headers: Object.fromEntries(part.requestHeaders.map((header) => [header.name, header.value])),
      body: data.subarray(part.offset, part.offset + part.length),
    });
    if (!response.ok) throw new Error(`Uploading ${name}: HTTP ${response.status}`);
  }
  const sourceFileChecksum = createHash("md5").update(data).digest("hex");
  await api("PATCH", `/v1/appScreenshots/${id}`, {
    data: { type: "appScreenshots", id, attributes: { uploaded: true, sourceFileChecksum } },
  });
  return id;
}

/** Waits until Apple has taken every picture of the set, and throws when it refuses one. */
async function processed(set, count) {
  const deadline = Date.now() + PROCESS_WAIT_MS;
  for (;;) {
    const shots = await shotsOf(set);
    const states = shots.map((shot) => shot.attributes.assetDeliveryState);
    const failed = states.find((state) => state?.state === "FAILED");
    if (failed) throw new Error(`Apple refused a picture: ${JSON.stringify(failed.errors)}`);
    if (shots.length === count && states.every((state) => state?.state === "COMPLETE")) return;
    if (Date.now() > deadline) throw new Error("Apple is still processing the pictures; look in App Store Connect");
    await sleep(5000);
  }
}

async function replace(localization, sets, locale, device) {
  const type = DISPLAYS[device];
  const files = pictures(locale, device);
  const set =
    sets.find((each) => each.attributes.screenshotDisplayType === type) ??
    (
      await api("POST", "/v1/appScreenshotSets", {
        data: {
          type: "appScreenshotSets",
          attributes: { screenshotDisplayType: type },
          relationships: { appStoreVersionLocalization: rel("appStoreVersionLocalizations", localization.id) },
        },
      })
    ).data;
  const old = await shotsOf(set);
  for (const shot of old) await save(shot, join(OUT, "replaced", locale, device));
  // Old and new together can be more than Apple takes, so the old ones go first.
  for (const shot of old) await api("DELETE", `/v1/appScreenshots/${shot.id}`);
  const ids = [];
  for (const file of files) ids.push(await upload(set.id, file));
  await api("PATCH", `/v1/appScreenshotSets/${set.id}/relationships/appScreenshots`, {
    data: ids.map((id) => ({ type: "appScreenshots", id })),
  });
  await processed(set, files.length);
  console.log(`${locale} ${device}: ${old.length} taken off, ${files.length} put on`);
}

async function main(apply) {
  const app = await appId();
  const versions = await api("GET", `/v1/apps/${app}/appStoreVersions?filter[platform]=IOS&limit=5`);
  for (const { attributes } of versions.data) console.log(`${attributes.versionString}: ${attributes.appStoreState}`);
  const version = versions.data.find((each) => EDITABLE.includes(each.attributes.appStoreState));
  // With nothing to change, still show what the newest version has.
  const shown = version ?? versions.data[0];
  const found = await api("GET", `/v1/appStoreVersions/${shown.id}/appStoreVersionLocalizations`);
  const byLocale = new Map();
  for (const localization of found.data) {
    const sets = (await api("GET", `/v1/appStoreVersionLocalizations/${localization.id}/appScreenshotSets`)).data;
    byLocale.set(localization.attributes.locale, { localization, sets });
    console.log(`${shown.attributes.versionString} ${localization.attributes.locale}:`);
    for (const set of sets) console.log(`  ${set.attributes.screenshotDisplayType}: ${(await shotsOf(set)).length} pictures`);
  }
  if (!version) throw new Error("No version can be changed now: add the next one in App Store Connect first");
  const missing = LOCALES.filter((locale) => !byLocale.has(locale));
  if (missing.length) throw new Error(`${version.attributes.versionString} has no ${missing.join(", ")} page`);
  if (!apply) return console.log(`Nothing changed. Add --apply to replace those of ${version.attributes.versionString}`);
  // Everything is read before the first picture goes, so that a missing one stops it with the page untouched.
  for (const locale of LOCALES) for (const device of Object.keys(DISPLAYS)) pictures(locale, device);
  for (const locale of LOCALES) {
    const { localization, sets } = byLocale.get(locale);
    for (const device of Object.keys(DISPLAYS)) await replace(localization, sets, locale, device);
  }
}

main(process.argv.includes("--apply")).catch((error) => {
  console.error(error.message);
  process.exit(1);
});
