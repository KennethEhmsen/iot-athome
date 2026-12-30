import { render, screen } from "@testing-library/react";
import type { User } from "oidc-client-ts";
import { MemoryRouter } from "react-router-dom";
import App from "./App";
import { AuthContext, type AuthState } from "./auth/AuthContext";

vi.mock("./pages/Home", () => ({ default: () => <p>Welcome</p> }));

const show = (auth: AuthState, path = "/") =>
  render(
    <AuthContext.Provider value={auth}>
      <MemoryRouter initialEntries={[path]}>
        <App />
      </MemoryRouter>
    </AuthContext.Provider>,
  );

const user = { profile: { preferred_username: "kim" } } as User;

describe("App", () => {
  it("opens directly when no login is configured", () => {
    show({ user: null, loading: false, enabled: false });
    expect(screen.getByText("IoT-AtHome")).toBeInTheDocument();
    expect(screen.getByText("Welcome")).toBeInTheDocument();
  });

  it.each(["/", "/devices", "/devices/1/history"])("asks for a login on %s", (path) => {
    show({ user: null, loading: false, enabled: true }, path);
    expect(screen.getByRole("button", { name: "Sign in" })).toBeInTheDocument();
    expect(screen.queryByRole("navigation")).toBeNull();
    expect(screen.queryByText("Welcome")).toBeNull();
  });

  it("doesn't flash the login while a stored session is checked", () => {
    show({ user: null, loading: true, enabled: true });
    expect(screen.queryByRole("button", { name: "Sign in" })).toBeNull();
    expect(screen.queryByText("Welcome")).toBeNull();
  });

  it("shows the panel and the name once signed in", () => {
    show({ user, loading: false, enabled: true });
    expect(screen.getByText("Welcome")).toBeInTheDocument();
    expect(screen.getByText("kim")).toBeInTheDocument();
  });
});
