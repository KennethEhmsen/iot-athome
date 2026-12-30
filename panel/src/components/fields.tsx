import { useEffect, useState, type ReactNode } from "react";
import { field } from "./styles";

export const Group = ({ legend, children }: { legend: string; children: ReactNode }) => (
  <fieldset>
    <legend className="mb-1 text-sm text-white/70">{legend}</legend>
    {children}
  </fieldset>
);

export const Check = ({
  label,
  checked,
  onChange,
}: {
  label: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
}) => (
  <label className="flex min-h-11 items-center gap-3">
    <input
      type="checkbox"
      className="h-5 w-5 shrink-0 accent-emerald-600"
      checked={checked}
      onChange={(e) => onChange(e.target.checked)}
    />
    {label}
  </label>
);

export function NumberField({
  label,
  value,
  onChange,
  ...limits
}: {
  label: string;
  value: number;
  onChange: (value: number) => void;
  min: number;
  max: number;
  step?: number;
}) {
  // Its own text, so that it can be empty while someone types.
  const [text, setText] = useState(String(value));
  useEffect(() => setText((t) => (Number(t) === value ? t : String(value))), [value]);
  return (
    <label className="text-sm text-white/70">
      {label}
      <input
        type="number"
        required
        {...limits}
        className={`${field} mt-1 block w-28`}
        value={text}
        onChange={(e) => {
          setText(e.target.value);
          if (e.target.value && e.target.validity.valid) onChange(e.target.valueAsNumber);
        }}
      />
    </label>
  );
}
