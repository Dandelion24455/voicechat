package ws

import (
	"fmt"
	"net/http"
	"net/http/httptest"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

func testClient() *Client {
	return &Client{out: make(chan []byte, 1), done: make(chan struct{})}
}

func TestSlowPeerIsolation(t *testing.T) {
	hub := NewHub(nil, nil)
	slow, fast, other := testClient(), testClient(), testClient()
	hub.rooms["a"] = map[*Client]struct{}{slow: {}, fast: {}}
	hub.rooms["b"] = map[*Client]struct{}{other: {}}
	slow.out <- nil
	for i := 0; i < 3; i++ {
		hub.broadcast("a", Message{Type: "speaking"})
		select {
		case <-fast.out:
		default:
			t.Fatal("healthy peer blocked")
		}
	}
	select {
	case <-slow.done:
	default:
		t.Fatal("slow peer still active")
	}
	if len(other.out) != 0 {
		t.Fatal("wrong room")
	}
	w := httptest.NewRecorder()
	hub.Metrics(w, httptest.NewRequest("GET", "/metrics", nil))
	for _, want := range []string{"puff_ws_rooms 2", "puff_ws_connections 3", "puff_ws_broadcasts_total 3", "puff_ws_slow_disconnects_total 1"} {
		if !strings.Contains(w.Body.String(), want+"\n") {
			t.Error(want)
		}
	}
}

func BenchmarkBroadcast(b *testing.B) {
	for _, size := range []int{10, 100, 1000} {
		b.Run(fmt.Sprint(size), func(b *testing.B) {
			hub := NewHub(nil, nil)
			room := make(map[*Client]struct{})
			hub.rooms["bench"] = room
			for i := 0; i < size; i++ {
				room[testClient()] = struct{}{}
			}
			msg := Message{Type: "speaking", Speaking: true, UserID: "speaker"}
			b.ReportAllocs()
			b.ResetTimer()
			for i := 0; i < b.N; i++ {
				hub.broadcast("bench", msg)
				for client := range room {
					<-client.out
				}
			}
		})
	}
}

// Local loopback load test. Exercise the actual writer goroutines and
// WebSocket frames, excluding the DB, Redis and media plane.
func TestLoopbackBroadcast(t *testing.T) {
	if testing.Short() {
		t.Skip("loopback")
	}
	hub := NewHub(nil, nil)
	const peers, rounds = 32, 50
	room := make(map[*Client]struct{})
	hub.rooms["test"] = room
	accepted := make(chan *Client, peers)
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		conn, err := hub.upgrader.Upgrade(w, r, nil)
		if err != nil {
			t.Error(err)
			return
		}
		c := &Client{Conn: conn, out: make(chan []byte, 64), done: make(chan struct{})}
		accepted <- c
		hub.writeLoop(c)
	}))
	defer srv.Close()
	done := make(chan error, peers)
	for i := 0; i < peers; i++ {
		ws, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(srv.URL, "http"), nil)
		if err != nil {
			t.Fatal(err)
		}
		defer ws.Close()
		client := <-accepted
		defer client.stop()
		room[client] = struct{}{}
		go func() {
			ws.SetReadDeadline(time.Now().Add(10 * time.Second))
			for n := 0; n < rounds; n++ {
				var msg Message
				if err := ws.ReadJSON(&msg); err != nil {
					done <- err
					return
				}
				if msg.UserID != strconv.Itoa(n) {
					done <- fmt.Errorf("wrong order %q at %d", msg.UserID, n)
					return
				}
			}
			done <- nil
		}()
	}
	start := time.Now()
	for i := 0; i < rounds; i++ {
		hub.broadcast("test", Message{Type: "speaking", UserID: strconv.Itoa(i)})
	}
	for range peers {
		if err := <-done; err != nil {
			t.Fatal(err)
		}
	}
	t.Logf("%d deliveries in %s", peers*rounds, time.Since(start))
}
