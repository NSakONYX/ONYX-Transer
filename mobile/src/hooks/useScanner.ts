import { useEffect, useRef, useState, type RefObject } from "react";

export type ScannerState = "starting" | "running" | "found" | "denied" | "unavailable";

/** The part of the picture that is examined, in pixels. A larger one only takes longer. */
const SIZE = 640;
const INTERVAL = 150;

/**
 * Reads one QR code with the camera while the app is visible, and turns the camera off again.
 * The pictures stay in this function. Android asks for the permission on the first use.
 */
export function useScanner(video: RefObject<HTMLVideoElement | null>, onText: (text: string) => void) {
  const [state, setState] = useState<ScannerState>("starting");
  const [round, setRound] = useState(0);
  const report = useRef(onText);
  useEffect(() => { report.current = onText; });

  useEffect(() => {
    let active = true;
    let opening = false;
    let stream: MediaStream | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = SIZE;
    const context = canvas.getContext("2d", { willReadFrequently: true });
    const decoder = import("qr/decode.js");

    function stop() {
      clearTimeout(timer);
      stream?.getTracks().forEach((track) => track.stop());
      stream = undefined;
    }

    async function read() {
      const { decodeQR } = await decoder;
      const player = video.current;
      if (!stream || !player || !context) return;
      const side = Math.min(player.videoWidth, player.videoHeight);
      if (side) {
        context.drawImage(player, (player.videoWidth - side) / 2, (player.videoHeight - side) / 2, side, side, 0, 0, SIZE, SIZE);
        let text = "";
        try {
          text = decodeQR(context.getImageData(0, 0, SIZE, SIZE));
        } catch {
          // Most pictures contain no code.
        }
        if (text) {
          active = false;
          stop();
          setState("found");
          report.current(text);
        }
      }
      if (stream) timer = setTimeout(() => void read(), INTERVAL);
    }

    async function open() {
      if (!active || opening || stream || document.hidden) return;
      opening = true;
      setState("starting");
      try {
        const opened = await navigator.mediaDevices.getUserMedia({
          audio: false, video: { facingMode: "environment", width: { ideal: 1280 }, height: { ideal: 720 } },
        });
        stream = opened;
        // The camera never runs behind another app. It opens again once the page is visible.
        if (!active || document.hidden) return stop();
        if (video.current) {
          video.current.srcObject = opened;
          await video.current.play();
        }
        setState("running");
        void read();
      } catch (error) {
        stop();
        // Leaving the app while the camera starts is no failure.
        if (active && !document.hidden) setState(error instanceof DOMException && error.name === "NotAllowedError" ? "denied" : "unavailable");
      } finally {
        opening = false;
      }
    }

    const changed = () => {
      if (!document.hidden) void open();
      // The question for the permission hides the page as well.
      else if (!opening) stop();
    };
    document.addEventListener("visibilitychange", changed);
    void open();
    return () => {
      active = false;
      document.removeEventListener("visibilitychange", changed);
      stop();
    };
  }, [video, round]);

  return { state, scanAgain: () => setRound((round) => round + 1) };
}
