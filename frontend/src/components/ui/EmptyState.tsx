import type { LucideIcon } from "lucide-react";

export function EmptyState({ icon: Icon, label }: { icon: LucideIcon; label: string }) {
  return (
    <div className="empty-state">
      <Icon aria-hidden="true" size={18} />
      <span>{label}</span>
    </div>
  );
}
