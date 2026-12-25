package ws

import (
	"context"
	"encoding/json"
	"log"
	"sync"
	"sync/atomic"
	"time"
	"voicechat-server/middleware"

	"github.com/gin-gonic/gin"
	"github.com/gorilla/websocket"
	"github.com/redis/go-redis/v9"
)

const memberTTL = 3 * time.Minute
const refreshInterval = 1 * time.Minute

type Client struct {
	Conn     *websocket.Conn
	UserID   string
	PlayerID string
	Username string
	RoomID   string
	out      chan []byte
	done     chan struct{}
	stopOnce sync.Once
}

type Message struct {
	Type     string   `json:"type"`
	UserID   string   `json:"user_id,omitempty"`
	PlayerID string   `json:"player_id,omitempty"`
	Username string   `json:"username,omitempty"`
	RoomID   string   `json:"room_id,omitempty"`
	Speaking bool     `json:"speaking,omitempty"`
	Members  []Member `json:"members,omitempty"`
}

type Member struct {
	UserID   string `json:"user_id"`
	PlayerID string `json:"player_id"`
	Username string `json:"username"`
}

type Hub struct {
	mu              sync.RWMutex
	rooms           map[string]map[*Client]struct{}
	slowDisconnects atomic.Uint64
	writeErrors     atomic.Uint64
	broadcasts      atomic.Uint64
	rdb             *redis.Client
	upgrader        websocket.Upgrader
}

func NewHub(rdb *redis.Client, allowedOrigins []string) *Hub {
	return &Hub{
		rooms:    make(map[string]map[*Client]struct{}),
		rdb:      rdb,
		upgrader: websocket.Upgrader{CheckOrigin: middleware.OriginChecker(allowedOrigins)},
	}
}

func (hub *Hub) Handle(c *gin.Context) {
	roomID := c.Param("id")
	userID := c.GetString("user_id")
	playerID := c.GetString("player_id")
	username := c.GetString("username")

	conn, err := hub.upgrader.Upgrade(c.Writer, c.Request, nil)
	if err != nil {
		return
	}

	client := &Client{
		Conn:     conn,
		UserID:   userID,
		PlayerID: playerID,
		Username: username,
		RoomID:   roomID,
		out:      make(chan []byte, 64),
		done:     make(chan struct{}),
	}

	hub.mu.Lock()
	if hub.rooms[roomID] == nil {
		hub.rooms[roomID] = make(map[*Client]struct{})
	}
	hub.rooms[roomID][client] = struct{}{}
	hub.mu.Unlock()

	go hub.writeLoop(client)
	hub.addMember(roomID, userID, playerID, username)
	hub.broadcastMembers(roomID)

	// Periodic TTL refresh — keeps Redis keys alive while connected
	go func() {
		ticker := time.NewTicker(refreshInterval)
		defer ticker.Stop()
		for {
			select {
			case <-ticker.C:
				hub.refreshMember(roomID, userID)
			case <-client.done:
				return
			}
		}
	}()

	defer func() {
		client.stop()
		hub.mu.Lock()
		delete(hub.rooms[roomID], client)
		sameUser := false
		for other := range hub.rooms[roomID] {
			if other.UserID == userID {
				sameUser = true
				break
			}
		}
		if len(hub.rooms[roomID]) == 0 {
			delete(hub.rooms, roomID)
		}
		hub.mu.Unlock()
		if !sameUser {
			hub.removeMember(roomID, userID)
		}
		hub.broadcastMembers(roomID)
	}()

	conn.SetReadLimit(4096)
	// Read deadline ensures ReadJSON won't block forever on a dead connection
	conn.SetReadDeadline(time.Now().Add(2 * time.Minute))
	conn.SetPongHandler(func(string) error {
		conn.SetReadDeadline(time.Now().Add(2 * time.Minute))
		return nil
	})

	for {
		var msg Message
		if err := conn.ReadJSON(&msg); err != nil {
			break
		}
		if msg.Type == "members" {
			continue
		}
		msg.UserID = userID
		msg.PlayerID = playerID
		msg.Members = nil
		msg.Username = username
		msg.RoomID = roomID
		hub.broadcast(roomID, msg)
	}
}

func (hub *Hub) addMember(roomID, userID, playerID, username string) {
	ctx := context.Background()
	membersKey := "room:" + roomID + ":members"
	userKey := "user:" + userID
	hub.rdb.SAdd(ctx, membersKey, userID)
	hub.rdb.Expire(ctx, membersKey, memberTTL)
	hub.rdb.HSet(ctx, userKey, map[string]interface{}{
		"player_id": playerID,
		"username":  username,
		"room_id":   roomID,
	})
	hub.rdb.Expire(ctx, userKey, memberTTL)
}

func (hub *Hub) refreshMember(roomID, userID string) {
	ctx := context.Background()
	hub.rdb.Expire(ctx, "room:"+roomID+":members", memberTTL)
	hub.rdb.Expire(ctx, "user:"+userID, memberTTL)
}

func (hub *Hub) removeMember(roomID, userID string) {
	ctx := context.Background()
	hub.rdb.SRem(ctx, "room:"+roomID+":members", userID)
	hub.rdb.Del(ctx, "user:"+userID)
}

func (hub *Hub) broadcastMembers(roomID string) {
	members := hub.getMembers(roomID)
	msg := Message{Type: "members", Members: members}
	hub.broadcast(roomID, msg)
}

func (hub *Hub) getMembers(roomID string) []Member {
	ctx := context.Background()
	userIDs, _ := hub.rdb.SMembers(ctx, "room:"+roomID+":members").Result()
	var members []Member
	for _, uid := range userIDs {
		username, _ := hub.rdb.HGet(ctx, "user:"+uid, "username").Result()
		playerID, _ := hub.rdb.HGet(ctx, "user:"+uid, "player_id").Result()
		members = append(members, Member{UserID: uid, PlayerID: playerID, Username: username})
	}
	return members
}

func (hub *Hub) broadcast(roomID string, msg Message) {
	data, err := json.Marshal(msg)
	if err != nil {
		log.Printf("ws marshal: %v", err)
		return
	}
	hub.broadcasts.Add(1)
	hub.mu.RLock()
	defer hub.mu.RUnlock()
	for client := range hub.rooms[roomID] {
		select {
		case <-client.done:
		case client.out <- data:
		default:
			// A stalled peer must never delay other members. Its writer closes
			// the socket, waking the read loop and triggering normal cleanup.
			if client.stop() {
				hub.slowDisconnects.Add(1)
			}
		}
	}
}

func (client *Client) stop() bool {
	stopped := false
	client.stopOnce.Do(func() { close(client.done); stopped = true })
	return stopped
}

func (hub *Hub) writeLoop(client *Client) {
	defer client.Conn.Close()
	defer client.stop()
	ping := time.NewTicker(30 * time.Second)
	defer ping.Stop()
	for {
		kind := websocket.TextMessage
		var data []byte
		select {
		case <-client.done:
			return
		case <-ping.C:
			kind = websocket.PingMessage
		case data = <-client.out:
		}
		select {
		case <-client.done:
			return
		default:
		}
		err := client.Conn.SetWriteDeadline(time.Now().Add(5 * time.Second))
		if err == nil {
			err = client.Conn.WriteMessage(kind, data)
		}
		if err != nil {
			hub.writeErrors.Add(1)
			log.Printf("room websocket write: %v", err)
			return
		}
	}
}
