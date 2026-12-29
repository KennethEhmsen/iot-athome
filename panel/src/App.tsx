import { NavLink, Route, Routes } from "react-router-dom";
import { useAuth } from "./auth/useAuth";
import { signIn, signOut } from "./auth/oidc";
import { ErrorBoundary } from "./ErrorBoundary";
import { Icon } from "./icons/Icon";
import Callback from "./pages/Callback";
import DeviceHistory from "./pages/DeviceHistory";
import Devices from "./pages/Devices";
import Home from "./pages/Home";

export default function App() {
  return (
    <div className="min-h-screen flex flex-col">
      <header className="border-b border-white/10 px-6 py-4 flex items-center justify-between gap-4">
        <h1>
          <img src="/logo-dark.svg" alt="" width={163} height={36} className="h-9 w-auto" />
          <span className="sr-only">IoT-AtHome</span>
        </h1>
        <nav className="flex gap-4 text-sm">
          <NavLink to="/" className={linkClass} end>
            <Icon name="home" className="hidden sm:block h-5 w-5" />
            Home
          </NavLink>
          <NavLink to="/devices" className={linkClass}>
            <Icon name="devices" className="hidden sm:block h-5 w-5" />
            Devices
          </NavLink>
        </nav>
        <UserBadge />
      </header>
      <main className="flex-1 p-6 max-w-6xl w-full mx-auto">
        <ErrorBoundary>
          <Routes>
            <Route path="/" element={<Home />} />
            <Route path="/devices" element={<Devices />} />
            <Route path="/devices/:id/history" element={<DeviceHistory />} />
            <Route path="/callback" element={<Callback />} />
          </Routes>
        </ErrorBoundary>
      </main>
      <footer className="border-t border-white/10 px-6 py-3 text-xs text-white/40">
        M1 walking skeleton &mdash; plugin runtime + auth land in M2.
      </footer>
    </div>
  );
}

const linkClass = ({ isActive }: { isActive: boolean }) =>
  `flex items-center gap-1.5 ${isActive ? "text-white" : "text-white/50 hover:text-white/80"}`;

function UserBadge() {
  const { user, loading, enabled } = useAuth();
  if (!enabled) {
    return (
      <span className="text-xs text-white/40" title="OIDC disabled — dev mode">
        dev
      </span>
    );
  }
  if (loading) return <span className="text-xs text-white/40">…</span>;
  if (!user) {
    return (
      <button
        type="button"
        onClick={() => void signIn()}
        className="text-xs px-3 py-1 rounded bg-emerald-500/20 border border-emerald-500/40 text-emerald-200 hover:bg-emerald-500/30"
      >
        Sign in
      </button>
    );
  }
  const name = user.profile.preferred_username || user.profile.email || user.profile.sub;
  return (
    <div className="flex items-center gap-2 text-xs">
      <span className="text-white/70">{name}</span>
      <button
        type="button"
        onClick={() => void signOut()}
        className="text-white/40 hover:text-white/80"
      >
        Sign out
      </button>
    </div>
  );
}
