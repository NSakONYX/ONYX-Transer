import { useEffect, useRef, useState } from "react";
import { Link2, ShieldCheck, X } from "lucide-react";
import { useBackend } from "../../context/BackendProvider";
import { requestElementId } from "../../hooks/useNotificationFocus";
import { backendApi, describeError } from "../../services/backend";
import type { PairingAction, PairingOutcome, PairingSession } from "../../types/backend";

const outcomes: Record<PairingOutcome, string> = {
  success: "Devices securely paired.",
  rejected: "Pairing was declined.",
  cancelled: "Pairing was cancelled.",
  expired: "Pairing timed out. Start a new request for a new code.",
  incorrect_code: "Incorrect code. All three attempts were used.",
  busy: "The other device is busy or has received too many requests. Try again in a minute.",
  connection_failed: "Could not connect or the pairing connection was interrupted.",
  verification_failed: "Could not verify the device identity or complete secure verification.",
  storage_failed: "Could not save device trust.",
  unconfirmed: "Trust was saved here. Could not confirm pairing on both devices. Review trust on both devices before retrying.",
};

function formatCode(code: string) {
  return code.length > 4 ? `${code.slice(0, 4)} ${code.slice(4)}` : code;
}

function DisplayCode({ id }: { id: string }) {
  const [code, setCode] = useState("");
  const [error, setError] = useState("");

  useEffect(() => {
    let active = true;
    void backendApi.pairingCode(id).then(
      (value) => { if (active) setCode(value); },
      (reason: unknown) => { if (active) setError(describeError(reason)); },
    );
    return () => { active = false; };
  }, [id]);

  return (
    <div className="pairing-code">
      <span>One-time pairing code</span>
      {code && <strong>{formatCode(code)}</strong>}
      {!code && !error && <span role="status">Loading code…</span>}
      {error && <span className="error-text" role="alert">{error}</span>}
    </div>
  );
}

function PairingCard({ session, now }: { session: PairingSession; now: number }) {
  const { id, phase, role, name, expires_at, remaining, incorrect } = session;
  const [code, setCode] = useState("");
  const [submitted, setSubmitted] = useState("");
  const [error, setError] = useState("");
  const inFlight = useRef(false);
  const step = `${phase}:${remaining}`;
  const seconds = Math.max(0, Math.ceil((Date.parse(expires_at) - now) / 1000));
  const countdown = `${String(Math.floor(seconds / 60)).padStart(2, "0")}:${String(seconds % 60).padStart(2, "0")}`;
  const inactive = !seconds || step === submitted;
  const isReceiver = role === "receiver";
  const title = phase === "request" ? "Pairing request" : phase === "confirm" ? "Confirm pairing" : "Pair device";

  async function act(action: PairingAction, input?: string) {
    if (inFlight.current || inactive) return;
    inFlight.current = true;
    setSubmitted(step);
    setError("");
    if (action === "submit") setCode("");
    try {
      await backendApi.pairingAction(id, action, input);
    } catch (reason) {
      setError(describeError(reason));
      setSubmitted("");
    } finally {
      inFlight.current = false;
    }
  }

  return (
    <article className="pairing-card" id={requestElementId(id)} tabIndex={-1} aria-labelledby={`pairing-title-${id}`}>
      <div className="pairing-heading">
        <Link2 size={17} aria-hidden="true" />
        <h2 id={`pairing-title-${id}`}>{title}</h2>
        <span className="pairing-countdown">Expires in {countdown}</span>
      </div>
      <p className="pairing-peer" role="status">
        {phase === "request" ? <><strong>{name}</strong> wants to pair.</> : <strong>{name}</strong>}
        {phase === "connecting" && " · Connecting…"}
        {phase === "waiting" && " · Waiting for them to accept…"}
        {phase === "verifying" && " · Verifying code…"}
        {phase === "waiting_confirmation" && " · Waiting for their confirmation…"}
        {phase === "finalizing" && " · Saving trust on both devices…"}
      </p>
      {phase === "confirm" && <p className="field-note">
        Code verified. Confirm that you want to trust this device <span title={session.fingerprint}>({session.fingerprint.slice(0, 12)})</span>.
      </p>}
      {phase === "code" && seconds > 0 && isReceiver && <DisplayCode id={id} />}
      {phase === "code" && seconds > 0 && !isReceiver && (
        <form className="pairing-entry" onSubmit={(event) => {
          event.preventDefault();
          if (code.length === 8) void act("submit", code);
        }}>
          <label htmlFor={`pairing-code-${id}`}>Enter the code shown on {name}</label>
          <input id={`pairing-code-${id}`} inputMode="numeric" autoComplete="off" spellCheck={false}
            autoFocus value={formatCode(code)} placeholder="0000 0000" disabled={inactive}
            onChange={(event) => setCode(event.target.value.replace(/\D/g, "").slice(0, 8))} />
          {incorrect && <p className="error-text" role="alert">
            Incorrect code. {remaining} {remaining === 1 ? "attempt" : "attempts"} left.
          </p>}
          <div className="button-group">
            <button type="button" className="button" disabled={inactive} onClick={() => void act("cancel")}>Cancel</button>
            <button type="submit" className="button primary-button" disabled={inactive || code.length !== 8}>Verify code</button>
          </div>
        </form>
      )}
      {seconds > 0 && (phase === "request" || phase === "confirm") && (
        <div className="button-group">
          <button type="button" className="button" disabled={inactive} onClick={() => void act("decline")}>Decline</button>
          <button type="button" className="button primary-button" disabled={inactive}
            onClick={() => void act(phase === "request" ? "accept" : "confirm")}>
            {phase === "request" ? "Accept" : "Confirm"}
          </button>
        </div>
      )}
      {phase !== "request" && phase !== "confirm" && phase !== "finalizing" && (phase !== "code" || isReceiver) && (
        <button type="button" className="button" disabled={inactive} onClick={() => void act("cancel")}>Cancel</button>
      )}
      {error && <p className="error-text" role="alert">{error}</p>}
    </article>
  );
}

export function PairingPanel() {
  const { view } = useBackend();
  const pairing = view.status === "connected" ? view.snapshot?.pairing : undefined;
  const active = Boolean(pairing?.sessions.length);
  const [now, setNow] = useState(Date.now);
  const [dismissed, setDismissed] = useState<string[]>([]);

  useEffect(() => {
    if (!active) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 250);
    return () => window.clearInterval(timer);
  }, [active]);

  if (!pairing) return null;
  const results = [...pairing.results].reverse().filter((result) => !dismissed.includes(result.id));
  if (!active && !results.length) return null;

  return (
    <section className="pairing-panel" aria-label="LAN pairing">
      {pairing.sessions.map((session) => <PairingCard key={session.id} session={session} now={now} />)}
      {results.map((result) => (
        <div className="pairing-result" data-success={result.phase === "success"} key={result.id}>
          {result.phase === "success" && <ShieldCheck size={17} aria-hidden="true" />}
          <div role="status"><strong>{result.name}</strong> · {outcomes[result.phase]}</div>
          <button className="icon-button" type="button" aria-label={`Dismiss pairing result for ${result.name}`}
            onClick={() => setDismissed((previous) => [...previous.slice(-7), result.id])}>
            <X size={15} aria-hidden="true" />
          </button>
        </div>
      ))}
    </section>
  );
}
