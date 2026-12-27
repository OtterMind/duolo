// Where the phone apps are in the stores' reviews. Only reads (GET).
import { env, jwt } from "./lib/stores.mjs";
const now = Math.floor(Date.now() / 1000);
const get = async (url, token) => {
  const r = await fetch(url, { headers: { Authorization: `Bearer ${token}` } });
  const text = await r.text();
  if (!r.ok) throw new Error(`GET ${new URL(url).pathname}: HTTP ${r.status} ${text.slice(0, 300)}`);
  return JSON.parse(text);
};
async function apple() {
  const token = jwt({ alg: "ES256", kid: env("APPLE_API_KEY_ID"), typ: "JWT" },
    { iss: env("APPLE_API_ISSUER"), iat: now, exp: now + 600, aud: "appstoreconnect-v1" }, env("APPLE_API_KEY_P8"));
  const api = "https://api.appstoreconnect.apple.com";
  const app = (await get(`${api}/v1/apps?filter[bundleId]=io.duolo.app&limit=1`, token)).data[0].id;
  for (const v of (await get(`${api}/v1/apps/${app}/appStoreVersions?filter[platform]=IOS&limit=4`, token)).data) {
    const a = v.attributes;
    console.log("STATUS ios", a.versionString, a.appVersionState ?? a.appStoreState, "release:", a.releaseType);
  }
  for (const s of (await get(`${api}/v1/reviewSubmissions?filter[app]=${app}&filter[platform]=IOS&limit=5`, token)).data)
    console.log("STATUS ios submission", s.attributes.state, s.attributes.submittedDate);
}
async function google() {
  const account = JSON.parse(env("GOOGLE_PLAY_SERVICE_ACCOUNT"));
  const assertion = jwt({ alg: "RS256", typ: "JWT" }, { iss: account.client_email,
    scope: "https://www.googleapis.com/auth/androidpublisher", aud: account.token_uri, iat: now, exp: now + 600 }, account.private_key);
  const r = await fetch(account.token_uri, { method: "POST", headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ grant_type: "urn:ietf:params:oauth:grant-type:jwt-bearer", assertion }) });
  if (!r.ok) throw new Error(`Google sign-in: HTTP ${r.status}`);
  const token = (await r.json()).access_token;
  const found = await get("https://androidpublisher.googleapis.com/androidpublisher/v3/applications/io.duolo.app/tracks/production/releases", token);
  for (const x of found.releases ?? []) console.log("STATUS android", JSON.stringify(x).slice(0, 400));
}
for (const [name, ask] of [["ios", apple], ["android", google]]) await ask().catch((e) => console.log(`STATUS ${name} failed: ${e.message}`));
