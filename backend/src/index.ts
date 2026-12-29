import app from "./app";
import { startEventIndexer } from "./services/eventIndexer";

if (process.env.ENABLE_WORKERS === "true") {
  require("./workers/index");
}

const port = process.env.PORT || 4000;

app.listen(port, () => {
  console.log(`Backend listening on port ${port}`);
  if (process.env.ENABLE_INDEXER === "true") {
    startEventIndexer().catch((err) => console.error("[EventIndexer] Failed to start:", err));
  }
});
