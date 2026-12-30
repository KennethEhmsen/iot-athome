import { UserManager, WebStorageStateStore, type User } from "oidc-client-ts";

/**
 * OIDC configuration. Driven by Vite env:
 *   VITE_OIDC_AUTHORITY   e.g. http://localhost:8080/realms/iotathome
 *                         or a path on the panel's own address
 *   VITE_OIDC_CLIENT_ID   e.g. iot-panel
 *
 * When `VITE_OIDC_AUTHORITY` is absent the panel has no login, which works
 * only against a gateway running with `allow_anonymous`.
 */

const AUTHORITY = import.meta.env.VITE_OIDC_AUTHORITY as string | undefined;
const CLIENT_ID = (import.meta.env.VITE_OIDC_CLIENT_ID as string | undefined) ?? "iot-panel";

export const OIDC_ENABLED = !!AUTHORITY;

export const userManager: UserManager | null = AUTHORITY
  ? new UserManager({
      authority: new URL(AUTHORITY, location.origin).href,
      client_id: CLIENT_ID,
      redirect_uri: `${location.origin}/callback`,
      post_logout_redirect_uri: location.origin,
      response_type: "code",
      scope: "openid profile email",
      loadUserInfo: true,
      automaticSilentRenew: true,
      userStore: new WebStorageStateStore({ store: window.localStorage }),
    })
  : null;

/** The signed-in user. A token that ran out while the panel was closed is renewed. */
export async function currentUser(): Promise<User | null> {
  if (!userManager) return null;
  const user = await userManager.getUser();
  if (!user?.expired) return user;
  try {
    return user.refresh_token ? await userManager.signinSilent() : null;
  } catch {
    return null; // the session is over: sign in again
  }
}

export async function signIn(): Promise<void> {
  if (!userManager) return;
  await userManager.signinRedirect({ state: location.pathname });
}

let completing: Promise<string> | undefined;

/**
 * Finish the redirect flow; resolves to the page the user came from. The code
 * in the URL works once, so repeated calls share one exchange.
 */
export function completeSignIn(): Promise<string> {
  if (!userManager) return Promise.resolve("/");
  completing ??= userManager
    .signinRedirectCallback()
    .then((u) => (typeof u.state === "string" ? u.state : "/"));
  return completing;
}

export async function signOut(): Promise<void> {
  if (!userManager) return;
  // The service worker's copy of the device list must not outlive the login.
  if ("caches" in window) await caches.delete("api-devices");
  await userManager.signoutRedirect();
}

export async function getAccessToken(): Promise<string | null> {
  const u = await userManager?.getUser();
  return u && !u.expired ? u.access_token : null;
}
