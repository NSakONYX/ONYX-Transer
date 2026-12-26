import { Hexagon } from "lucide-react";

export function BrandMark() {
  return <span className="brand-mark"><Hexagon size={19} strokeWidth={2.2} aria-hidden="true" /></span>;
}

export function PageHeader({ title, children }: { title: string; children?: React.ReactNode }) {
  return (
    <header className="page-header">
      <BrandMark />
      <h1>{title}</h1>
      {children}
    </header>
  );
}
