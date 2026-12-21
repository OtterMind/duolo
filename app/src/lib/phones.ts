// The connection to Duolo's server and the paired phones, shared by everything that shows them (the sidebar's phone
// entry, the first-run guide, Settings → Phone): one poller at the shortest interval anyone asks for, and the
// one-time pairing code with its expiry.

import { useCallback, useEffect, useRef, useState } from "react";

import { api, type InstallCode, type LinkStatus, type Pairing, type PhoneView } from "./api";
import { pollVisible } from "./visibility";

export interface Phones {
  status: LinkStatus | null;
  /** Null until the first answer. */
  phones: PhoneView[] | null;
  pending: PhoneView | null;
}

let current: Phones = { status: null, phones: null, pending: null };
const watchers = new Map<symbol, { every: number; set(p: Phones): void }>();
let stopPolling: (() => void) | undefined;
let interval = Infinity;

/** Asks now; what fails keeps its last answer. */
function poll() {
  void Promise.all([api.linkStatus().catch(() => current.status), api.linkPhones().catch(() => undefined)]).then(
    ([status, phones]) => {
      current = phones === undefined
        ? { ...current, status }
        : { status, phones: phones.filter((p) => !p.approval), pending: phones.find((p) => p.approval) ?? null };
      watchers.forEach((w) => w.set(current));
    },
  );
}

function reschedule() {
  const every = Math.min(...[...watchers.values()].map((w) => w.every));
  if (every === interval) return;
  stopPolling?.();
  interval = every;
  stopPolling = Number.isFinite(every) ? pollVisible(poll, every, false) : undefined;
}

/** The connection and the phones, asked at least every `every` milliseconds while this is mounted. */
export function usePhones(every: number): Phones & { refresh(): void } {
  const [phones, setPhones] = useState(current);
  useEffect(() => {
    const id = Symbol();
    watchers.set(id, { every, set: setPhones });
    reschedule();
    if (!document.hidden) poll();
    return () => {
      watchers.delete(id);
      reschedule();
    };
  }, [every]);
  return { ...phones, refresh: poll };
}

/**
 * A one-time pairing code: made on `pair`, put away when it expires or when a phone not in `phones` before shows up
 * (it used the code), which is then `paired`. Phones still unknown (`null`) are not taken as none.
 */
export function usePairing(phones: PhoneView[] | null, pending: PhoneView | null, onError: (err: unknown) => void) {
  const [pairing, setPairing] = useState<Pairing | null>(null);
  const [making, setMaking] = useState(false);
  const [paired, setPaired] = useState<PhoneView | null>(null);
  const known = useRef<Set<string> | null>(null);

  useEffect(() => {
    if (!phones) return;
    const fresh = known.current ? phones.find((p) => !known.current!.has(p.id)) : undefined;
    if (fresh) {
      setPairing(null);
      setPaired(fresh);
    }
    known.current = new Set(phones.map((p) => p.id));
  }, [phones]);

  useEffect(() => {
    if (!pairing) return;
    // A scan consumes the code even when the user rejects the phone.
    if (pending) {
      setPairing(null);
      return;
    }
    const timer = window.setTimeout(() => setPairing(null), Math.max(0, pairing.expiresAt - Date.now()));
    return () => window.clearTimeout(timer);
  }, [pairing, pending]);

  const pair = useCallback(async () => {
    setMaking(true);
    try {
      setPairing(await api.linkPair());
    } catch (err) {
      onError(err);
    } finally {
      setMaking(false);
    }
  }, [onError]);

  return { pairing, making, pair, paired };
}

let installCode: Promise<InstallCode | null> | undefined;

/** The QR code that installs the phone app, asked once (the server doesn't change while Duolo runs). Null until known
 *  and when this computer has no server. */
export function useInstallCode(): InstallCode | null {
  const [code, setCode] = useState<InstallCode | null>(null);
  useEffect(() => {
    let live = true;
    // Asked again on the next mount when there's none yet (the link to the server may not be up yet).
    installCode ??= api
      .linkInstallCode()
      .catch(() => null)
      .then((c) => {
        if (!c) installCode = undefined;
        return c;
      });
    void installCode.then((c) => live && setCode(c));
    return () => {
      live = false;
    };
  }, []);
  return code;
}
