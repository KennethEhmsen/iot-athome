import { useEffect, useState } from "react";
import { request } from "./api/client";

let asked: Promise<boolean> | undefined;
let known = false;

/** Whether whoever is signed in may change rules, scenes and rooms. */
export function useAdmin(): boolean {
  const [admin, setAdmin] = useState(known);
  useEffect(() => {
    let alive = true;
    asked ??= request<{ admin: boolean }>("/me").then((me) => (known = me.admin));
    asked.then(
      (a) => alive && setAdmin(a),
      // The gateway refuses changes anyway. Ask again on the next page.
      () => (asked = undefined),
    );
    return () => {
      alive = false;
    };
  }, []);
  return admin;
}
