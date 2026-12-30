import type { Trace } from "./api/rules";

export const OUTCOMES: Record<Trace["outcome"], string> = {
  ran: "Ran",
  waiting: "Started, and is waiting",
  skipped: "Did not run",
  stopped: "Stopped on the way",
  cancelled: "Started over",
  failed: "Failed",
};
