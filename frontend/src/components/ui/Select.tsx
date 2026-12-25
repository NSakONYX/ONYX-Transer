import { ChevronDown } from "lucide-react";
import type { ComponentProps } from "react";

export function Select({ children, ...properties }: ComponentProps<"select">) {
  return (
    <span className="select-field">
      <select {...properties}>{children}</select>
      <ChevronDown aria-hidden="true" size={16} />
    </span>
  );
}
