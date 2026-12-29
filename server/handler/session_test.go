package handler

import (
	"bytes"
	"context"
	"encoding/json"
	"net/http/httptest"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/gin-gonic/gin"
	"github.com/golang-jwt/jwt/v5"
	"github.com/google/uuid"
	"github.com/redis/go-redis/v9"
	"voicechat-server/config"
	"voicechat-server/middleware"
	"voicechat-server/store"
)

func TestRejectInvalidRegistration(t *testing.T) {
	h := AuthHandler{}
	for _, tc := range [][2]string{{"  ", "123456"}, {" x ", "123456"}, {"用户", "12345"}, {"用户", strings.Repeat("中", 25)}} {
		b, _ := json.Marshal(gin.H{"username": tc[0], "password": tc[1]})
		w := httptest.NewRecorder()
		c, _ := gin.CreateTestContext(w)
		c.Request = httptest.NewRequest("POST", "/register", bytes.NewReader(b))
		h.Register(c)
		if w.Code != 400 {
			t.Fatalf("invalid registration returned %d", w.Code)
		}
	}
}

func TestSessionOutage(t *testing.T) {
	r := redis.NewClient(&redis.Options{Addr: "127.0.0.1:0"})
	r.Close()
	h := AuthHandler{Rdb: r}
	for _, handle := range []gin.HandlerFunc{middleware.Limit(r, 1), h.Logout} {
		w := httptest.NewRecorder()
		c, _ := gin.CreateTestContext(w)
		c.Request = httptest.NewRequest("POST", "/", nil)
		c.Set("session_key", "session:test")
		handle(c)
		if w.Code != 503 {
			t.Fatalf("closed Redis returned %d", w.Code)
		}
	}
}

// Opt in with disposable loopback PostgreSQL and Redis, never production settings.
func TestSessionLifecycle(t *testing.T) {
	pg, rd := os.Getenv("PUFF_TEST_PG_PORT"), os.Getenv("PUFF_TEST_REDIS_PORT")
	if pg == "" || rd == "" {
		t.Skip("requires disposable local databases")
	}
	db, e := store.NewDB("127.0.0.1", pg, "postgres", "local", "postgres")
	if e != nil {
		t.Fatal(e)
	}
	defer db.Pool.Close()
	if e = db.Migrate(context.Background()); e != nil {
		t.Fatal(e)
	}
	r := redis.NewClient(&redis.Options{Addr: "127.0.0.1:" + rd})
	defer r.Close()
	cfg := &config.Config{JWTSecret: uuid.NewString(), JWTExpiryHours: 1}
	h := AuthHandler{DB: db, Cfg: cfg, Rdb: r}
	g := gin.New()
	g.POST("/register", h.Register)
	g.POST("/login", h.Login)
	g.POST("/refresh", h.Refresh)
	g.POST("/revoke", h.Revoke)
	auth := middleware.Auth(cfg.JWTSecret, r)
	ok := func(c *gin.Context) { c.Status(204) }
	g.POST("/logout", auth, h.Logout)
	g.POST("/check", auth, ok)
	g.POST("/api/mediasoup/:id", auth, ok)
	g.POST("/limit/"+uuid.NewString(), middleware.Limit(r, 2), ok)
	call := func(path string, body gin.H, token string, expected int) map[string]any {
		t.Helper()
		b, _ := json.Marshal(body)
		req := httptest.NewRequest("POST", path, bytes.NewReader(b))
		if token != "" {
			req.Header.Set("Authorization", "Bearer "+token)
		}
		w := httptest.NewRecorder()
		g.ServeHTTP(w, req)
		if w.Code != expected {
			t.Fatalf("%s got %d expected %d", path, w.Code, expected)
		}
		if strings.Contains(w.Body.String(), "password_hash") {
			t.Fatal("unexpected hash")
		}
		if expected == 429 && w.Header().Get("Retry-After") == "" {
			t.Fatal("no retry interval")
		}
		var out map[string]any
		json.Unmarshal(w.Body.Bytes(), &out)
		return out
	}
	for _, route := range g.Routes() {
		if strings.HasPrefix(route.Path, "/limit/") {
			for _, code := range []int{204, 204, 429} {
				call(route.Path, nil, "", code)
			}
		}
	}
	legacy, err := jwt.NewWithClaims(jwt.SigningMethodHS256, jwt.MapClaims{
		"user_id": uuid.NewString(), "exp": time.Now().Add(time.Minute).Unix(),
	}).SignedString([]byte(cfg.JWTSecret))
	if err != nil {
		t.Fatal(err)
	}
	call("/check", nil, legacy, 204)
	call("/logout", nil, legacy, 200)
	call("/check", nil, legacy, 401)
	name := "测试" + uuid.NewString()[:10]
	user := gin.H{"username": " " + name + " ", "password": strings.Repeat("汉", 24)}
	a := call("/register", user, "", 201)
	token := a["token"].(string)
	if a["refresh_token"] != nil || a["user"].(map[string]any)["username"] != name {
		t.Fatal("unexpected registration result")
	}
	user["username"] = name
	call("/register", user, "", 409)
	call("/check", nil, token, 204)
	c := jwt.MapClaims{}
	if _, e := jwt.ParseWithClaims(token, c, func(*jwt.Token) (any, error) { return []byte(cfg.JWTSecret), nil }); e != nil {
		t.Fatal(e)
	}
	scoped, e := mintMediasoupToken(cfg, "room", c["user_id"].(string), c["player_id"].(string), name, c["sid"].(string))
	if e != nil {
		t.Fatal(e)
	}
	call("/api/mediasoup/room", nil, scoped, 204)
	call("/api/mediasoup/other", nil, scoped, 401)
	call("/check", nil, scoped, 401)
	call("/logout", nil, token, 200)
	call("/check", nil, token, 401)
	call("/api/mediasoup/room", nil, scoped, 401)
	b := call("/login", user, "", 200)
	other := b["token"].(string)
	if token == other {
		t.Fatal("duplicate token")
	}
	call("/check", nil, other, 204)
	user["remember"] = true
	d := call("/login", user, "", 200)
	first := d["token"].(string)
	refresh := gin.H{"refresh_token": d["refresh_token"]}
	renewed := call("/refresh", refresh, "", 200)["token"].(string)
	if first == renewed {
		t.Fatal("refresh reused JWT")
	}
	call("/check", nil, renewed, 204)
	call("/revoke", refresh, "", 200)
	call("/check", nil, first, 401)
	call("/check", nil, renewed, 401)
	call("/refresh", refresh, "", 401)
	call("/check", nil, other, 204)
	d = call("/login", user, "", 200)
	ttl, e := r.TTL(context.Background(), "session:"+sessionID(d["refresh_token"].(string))).Result()
	if e != nil || ttl < 29*24*time.Hour || ttl > 30*24*time.Hour {
		t.Fatal("unexpected session lifetime")
	}
	call("/logout", nil, d["token"].(string), 200)
	call("/refresh", gin.H{"refresh_token": d["refresh_token"]}, "", 401)
	r.Close()
	call("/check", nil, other, 503)
}
