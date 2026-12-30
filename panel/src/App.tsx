import { NavLink, Route, Routes, useLocation } from "react-router-dom";
import { useAuth } from "./auth/useAuth";
import { signOut } from "./auth/oidc";
import { ErrorBoundary } from "./ErrorBoundary";
import { Icon } from "./icons/Icon";
import Callback from "./pages/Callback";
import DeviceHistory from "./pages/DeviceHistory";
import Devices from "./pages/Devices";
import Home from "./pages/Home";
import Room from "./pages/Room";
import Rooms from "./pages/Rooms";
import Rule from "./pages/Rule";
import Rules from "./pages/Rules";
import SignIn from "./pages/SignIn";

export default function App() {
  const { user, loading, enabled } = useAuth();
  const location = useLocation();
  const signedIn = !enabled || !!user;
  const finishingSignIn = location.pathname === "/callback";
  return (
    <div className="min-h-screen flex flex-col">
      <header className="border-b border-white/10 px-6 py-4 flex flex-wrap items-center justify-between gap-4">
        <h1>
          <img src="/logo-dark.svg" alt="" width={163} height={36} className="h-9 w-auto" />
          <span className="sr-only">IoT-AtHome</span>
        </h1>
        {signedIn && (
          <nav className="flex gap-4 text-sm max-sm:order-last max-sm:w-full max-sm:justify-between">
            <NavLink to="/" className={linkClass} end>
              <Icon name="home" className="hidden sm:block h-5 w-5" />
              Home
            </NavLink>
            <NavLink to="/rooms" className={linkClass}>
              <Icon name="living-room" className="hidden sm:block h-5 w-5" />
              Rooms
            </NavLink>
            <NavLink to="/devices" className={linkClass}>
              <Icon name="devices" className="hidden sm:block h-5 w-5" />
              Devices
            </NavLink>
            <NavLink to="/rules" className={linkClass}>
              <Icon name="automation" className="hidden sm:block h-5 w-5" />
              Rules
            </NavLink>
          </nav>
        )}
        <UserBadge />
      </header>
      <main className="flex-1 p-6 max-w-6xl w-full mx-auto">
        <ErrorBoundary>
          {signedIn || finishingSignIn ? (
            <Routes>
              <Route path="/" element={<Home />} />
              <Route path="/rooms" element={<Rooms />} />
              <Route path="/rooms/:id" element={<Room />} />
              <Route path="/rules" element={<Rules />} />
              <Route path="/rules/:id" element={<Rule />} />
              {/* Not under rules/, where it could be a rule's id. */}
              <Route path="/new-rule" element={<Rule />} />
              <Route path="/devices" element={<Devices />} />
              <Route path="/devices/:id/history" element={<DeviceHistory />} />
              <Route path="/callback" element={<Callback />} />
            </Routes>
          ) : (
            !loading && <SignIn />
          )}
        </ErrorBoundary>
      </main>
      <footer className="border-t border-white/10 px-6 py-3 text-xs text-white/40">
        Developer preview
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
      <span className="text-xs text-white/40" title="No login configured">
        dev
      </span>
    );
  }
  if (loading) return <span className="text-xs text-white/40">…</span>;
  if (!user) return null;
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
