import { useMemo } from "react";
import { encodeQR } from "qr";
import { qrPath } from "../../../frontend/src/services/qr.ts";

/** The code stays dark on white in every theme, because some cameras read nothing else. */
export function QrCode({ text, label }: { text: string; label: string }) {
  const modules = useMemo(() => encodeQR(text, "raw", { ecc: "medium", border: 4 }), [text]);
  return (
    <svg className="qr-code" viewBox={`0 0 ${modules.length} ${modules.length}`} role="img" aria-label={label} shapeRendering="crispEdges">
      <path d={qrPath(modules)} />
    </svg>
  );
}
