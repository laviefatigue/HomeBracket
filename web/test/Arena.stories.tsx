import { apply, createLobbyArena, standings, type Arena } from "@arena/shared";
import { App } from "../src/App";

export default {
  title: "TournamentBracket",
  id: "tournament-bracket",
  parameters: { layout: "fullscreen" },
};

const demo = (count: number) =>
  apply(createLobbyArena(), { op: "seedDemo", count, seed: 1 });
const live = apply(demo(6), { op: "start", seed: 12 });
const completed = live.rounds[0]!.matches.reduce(
  (a, m) =>
    apply(a, {
      op: "report",
      matchId: m.id,
      result: [...m.seats]
        .reverse()
        .map((playerId) => ({ playerId, hp: 0 })),
    }),
  live,
);
const second = apply(completed, { op: "advance" });

function story(a: Arena, path = "/") {
  return {
    render: () => (
      <App
        preview={{
          ...a,
          version: 1,
          standings: standings(a),
          joinUrl: "http://127.0.0.1/join",
        }}
        previewPath={path}
      />
    ),
  };
}

export const Lobby = story(demo(5));
export const LiveBracket = story(second);
export const MobileJoin = story(demo(4), "/join");
