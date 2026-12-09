import { AppsPage } from "./Apps";
import { useHash } from "./ui";

// The app console: the repository's h5i-app projects, their guarantees,
// what changed and the mutation evidence. It reads and never drives: every
// route it calls is a GET, and every next step it suggests is a command to
// type.

export function App() {
  const [route, go] = useHash();
  return (
    <div className="app">
      <nav className="rail" aria-label="sections">
        <div className="rail-brand" title="read-only, loopback only">
          <b>h5i</b>
          <span>apps</span>
        </div>
        <button type="button" className="rail-item is-on" aria-current="page" onClick={() => go(["apps"])}>
          <span>Apps</span>
        </button>
        <div className="rail-foot">
          <b>reads, never drives.</b>
        </div>
      </nav>
      <div className="main">
        <AppsPage route={route[0] === "apps" ? route.slice(1) : []} go={go} />
      </div>
    </div>
  );
}
