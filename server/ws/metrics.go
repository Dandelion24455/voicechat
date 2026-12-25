package ws

import (
	"fmt"
	"net/http"
)

// Metrics exposes aggregate signaling data only, with no room or user labels.
func (hub *Hub) Metrics(w http.ResponseWriter, r *http.Request) {
	hub.mu.RLock()
	rooms := len(hub.rooms)
	connections := 0
	for _, members := range hub.rooms {
		connections += len(members)
	}
	hub.mu.RUnlock()
	w.Header().Set("Content-Type", "text/plain; version=0.0.4; charset=utf-8")
	fmt.Fprintf(w, `# TYPE puff_ws_rooms gauge
puff_ws_rooms %d
# TYPE puff_ws_connections gauge
puff_ws_connections %d
# TYPE puff_ws_broadcasts_total counter
puff_ws_broadcasts_total %d
# TYPE puff_ws_slow_disconnects_total counter
puff_ws_slow_disconnects_total %d
# TYPE puff_ws_write_errors_total counter
puff_ws_write_errors_total %d
`, rooms, connections, hub.broadcasts.Load(), hub.slowDisconnects.Load(), hub.writeErrors.Load())
}
