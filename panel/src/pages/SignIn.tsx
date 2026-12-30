import { useState } from "react";
import { signIn } from "../auth/oidc";

/** Shown instead of every page until someone is signed in. */
export default function SignIn() {
  const [error, setError] = useState<string | null>(null);
  const [leaving, setLeaving] = useState(false);

  const start = async () => {
    setError(null);
    setLeaving(true);
    try {
      await signIn();
    } catch (e) {
      setLeaving(false);
      setError(e instanceof Error ? e.message : String(e));
    }
  };

  return (
    <section className="mx-auto max-w-sm py-16 text-center space-y-4">
      <h2 className="text-2xl font-semibold">Sign in</h2>
      <p className="text-white/60">You need to sign in to see and control your home.</p>
      <button
        type="button"
        onClick={() => void start()}
        disabled={leaving}
        className="rounded-lg bg-emerald-500/20 border border-emerald-500/40 px-6 py-3 text-emerald-200 hover:bg-emerald-500/30 disabled:opacity-50"
      >
        Sign in
      </button>
      {error && (
        <p role="alert" className="text-sm text-rose-400">
          Could not reach the login service ({error}).
        </p>
      )}
    </section>
  );
}
