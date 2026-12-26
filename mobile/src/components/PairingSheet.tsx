import { useEffect, useRef, useState } from "react";
import { ShieldAlert, ShieldCheck } from "lucide-react";
import { useCore } from "../hooks/useCore.tsx";
import { useCountdown } from "../hooks/useCountdown.ts";
import { core, type PairingAction, type PairingOutcome, type PairingResult, type PairingSession } from "../services/core.ts";
import { Fingerprint } from "./Fingerprint.tsx";
import { Sheet } from "./Sheet.tsx";

const outcomes: Record<PairingOutcome, string> = {
  success: "The devices are securely paired. They can now send files to each other.",
  rejected: "Pairing was declined.",
  cancelled: "Pairing was cancelled.",
  expired: "Pairing timed out. Start again to get a new code.",
  incorrect_code: "Incorrect code. All three attempts were used.",
  busy: "The other device is busy or has received too many requests. Try again in a minute.",
  connection_failed: "Could not connect, or the connection was interrupted.",
  verification_failed: "Could not verify the identity of the device.",
  storage_failed: "Could not save the paired device.",
  unconfirmed: "This phone trusts the device now, but it is unknown whether the other device has finished too. If sending does not work, remove the device on both sides and pair again.",
};

const waiting: Partial<Record<PairingSession["phase"], string>> = {
  connecting: "Connecting…",
  waiting: "Accept the request on the other device.",
  verifying: "Checking the code…",
  waiting_confirmation: "Confirm the pairing on the other device.",
  finalizing: "Saving the pairing on both devices…",
};

function formatCode(code: string) {
  return code.length > 4 ? `${code.slice(0, 4)} ${code.slice(4)}` : code;
}

/** The code is not part of the state, so that it does not stay in memory. */
function ShownCode({ id }: { id: string }) {
  const { act } = useCore();
  const [code, setCode] = useState("");
  useEffect(() => {
    let active = true;
    void act(core.pairingCode(id).then((value) => { if (active) setCode(value); }));
    return () => { active = false; };
  }, [id, act]);
  return <output className="pairing-code">{formatCode(code) || "…"}</output>;
}

export function PairingSheet({ session }: { session: PairingSession }) {
  const { act } = useCore();
  const { id, phase, role, name, remaining, incorrect, fingerprint } = session;
  const [code, setCode] = useState("");
  const [answered, setAnswered] = useState("");
  const input = useRef<HTMLInputElement>(null);
  const seconds = useCountdown(session.expires_at);
  // A second press must not answer the next step.
  const step = `${phase}:${remaining}`;
  const inactive = !seconds || answered === step;
  const entering = phase === "code" && role === "initiator";

  useEffect(() => {
    if (entering) input.current?.focus();
  }, [entering, remaining]);

  async function answer(action: PairingAction, value?: string) {
    if (inactive) return;
    setAnswered(step);
    setCode("");
    if (!await act(core.answerPairing(id, action, value))) setAnswered("");
  }

  const leave = () => void answer(phase === "request" || phase === "confirm" ? "decline" : "cancel");
  const titles: Partial<Record<PairingSession["phase"], string>> = {
    request: "Pairing request", confirm: "Confirm pairing", code: entering ? "Enter the code" : "One-time code",
  };

  return (
    <Sheet title={titles[phase] ?? "Pair device"} onClose={leave} actions={<>
      {phase !== "finalizing" && (
        <button className="button" type="button" disabled={inactive} onClick={leave}>
          {phase === "request" || phase === "confirm" ? "Decline" : "Cancel"}
        </button>
      )}
      {phase === "request" && <button className="button primary" type="button" disabled={inactive} onClick={() => void answer("accept")}>Accept</button>}
      {phase === "confirm" && <button className="button primary" type="button" disabled={inactive} onClick={() => void answer("confirm")}>Confirm</button>}
      {entering && <button className="button primary" type="submit" form="pairing-form" disabled={inactive || code.length !== 8}>Verify</button>}
    </>}>
      {phase === "request" && <p className="lead"><strong>{name}</strong> wants to pair with this phone. Accept only if you have just started this on that device.</p>}
      {waiting[phase] && <p className="lead" role="status"><strong>{name}</strong><br />{waiting[phase]}</p>}
      {phase === "code" && !entering && <>
        <p className="lead">Enter this code on <strong>{name}</strong>.</p>
        <ShownCode id={id} />
      </>}
      {entering && (
        <form id="pairing-form" onSubmit={(event) => {
          event.preventDefault();
          if (code.length === 8) void answer("submit", code);
        }}>
          <label htmlFor="pairing-code">Enter the 8 digits that <strong>{name}</strong> shows.</label>
          <input id="pairing-code" ref={input} className="pairing-code" inputMode="numeric" autoComplete="off" spellCheck={false}
            placeholder="0000 0000" value={formatCode(code)} disabled={inactive}
            onChange={(event) => setCode(event.target.value.replace(/\D/g, "").slice(0, 8))} />
          {incorrect && <p className="error" role="alert">Incorrect code. {remaining} {remaining === 1 ? "attempt" : "attempts"} left.</p>}
        </form>
      )}
      {phase === "confirm" && <>
        <p className="lead">The code is correct. Do you want to trust <strong>{name}</strong>?</p>
        <Fingerprint value={fingerprint} />
      </>}
      <p className="note" role="timer">{seconds ? `Ends in ${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}` : "Timed out"}</p>
    </Sheet>
  );
}

export function PairingResultSheet({ result }: { result: PairingResult }) {
  const { act } = useCore();
  const good = result.phase === "success";
  const Icon = good ? ShieldCheck : ShieldAlert;
  const close = () => void act(core.dismissPairing(result.id));
  return (
    <Sheet title={good ? "Paired" : "Not paired"} onClose={close}
      actions={<button className="button primary" type="button" onClick={close}>OK</button>}>
      <p className="outcome" data-tone={good ? "good" : "warn"}><Icon size={26} aria-hidden="true" /><strong>{result.name}</strong></p>
      <p>{outcomes[result.phase]}</p>
    </Sheet>
  );
}
