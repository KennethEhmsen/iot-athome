import type { IconName } from "./names";

/** Decorative brand icon. Always pair it with visible text or an aria-label. */
export function Icon({ name, className = "h-6 w-6" }: { name: IconName; className?: string }) {
  return <img src={`/icons/${name}.svg`} alt="" className={className} />;
}
