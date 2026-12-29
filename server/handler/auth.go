package handler

import (
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"log"
	"math/big"
	"net/http"
	"strings"
	"time"
	"unicode/utf8"
	"voicechat-server/config"
	"voicechat-server/middleware"
	"voicechat-server/model"
	"voicechat-server/store"

	"github.com/gin-gonic/gin"
	"github.com/golang-jwt/jwt/v5"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5/pgconn"
	"github.com/redis/go-redis/v9"
	"golang.org/x/crypto/bcrypt"
)

type AuthHandler struct {
	DB  *store.DB
	Cfg *config.Config
	Rdb *redis.Client
}

const playerIDChars = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"

func generatePlayerID() (string, error) {
	b := make([]byte, 4)
	for i := range b {
		n, err := rand.Int(rand.Reader, big.NewInt(int64(len(playerIDChars))))
		if err != nil {
			return "", err
		}
		b[i] = playerIDChars[n.Int64()]
	}
	return string(b), nil
}

func uniqueConflict(err error, constraint string) bool {
	var pgErr *pgconn.PgError
	return errors.As(err, &pgErr) && pgErr.Code == "23505" && pgErr.ConstraintName == constraint
}

// Rely on the database's unique constraint, including concurrent registrations.
func withPlayerID(save func(string) error) error {
	for attempt := 0; attempt < 8; attempt++ {
		id, err := generatePlayerID()
		if err != nil {
			return err
		}
		err = save(id)
		if !uniqueConflict(err, "users_player_id_key") {
			return err
		}
	}
	return errors.New("player ID allocation failed")
}

func (h *AuthHandler) Register(c *gin.Context) {
	var req struct {
		Remember bool   `json:"remember"`
		Username string `json:"username" binding:"required"`
		Password string `json:"password" binding:"required,min=6,max=128"`
	}
	if err := c.ShouldBindJSON(&req); err != nil {
		c.JSON(http.StatusBadRequest, gin.H{"error": "Username 2-32 chars. Password at least 6 chars, at most 72 bytes."})
		return
	}

	req.Username = strings.TrimSpace(req.Username)
	if n := utf8.RuneCountInString(req.Username); n < 2 || n > 32 || strings.ContainsRune(req.Username, 0) {
		c.JSON(400, gin.H{"error": "Username must contain 2-32 characters."})
		return
	}
	if len(req.Password) > 72 {
		c.JSON(http.StatusBadRequest, gin.H{"error": "Password must be at most 72 bytes."})
		return
	}

	hash, err := bcrypt.GenerateFromPassword([]byte(req.Password), bcrypt.DefaultCost)
	if err != nil {
		c.JSON(http.StatusInternalServerError, gin.H{"error": "hash failed"})
		return
	}

	user := &model.User{
		ID:           uuid.NewString(),
		Username:     req.Username,
		PasswordHash: string(hash),
		CreatedAt:    time.Now(),
	}
	err = withPlayerID(func(id string) error {
		user.PlayerID = id
		return h.DB.CreateUser(c.Request.Context(), user)
	})
	if uniqueConflict(err, "users_username_key") {
		c.JSON(http.StatusConflict, gin.H{"error": "username taken"})
		return
	}
	if err != nil {
		log.Printf("create user error: %v", err)
		c.JSON(http.StatusInternalServerError, gin.H{"error": "create user failed"})
		return
	}

	h.startSession(c, user, http.StatusCreated, req.Remember)
}

func (h *AuthHandler) Login(c *gin.Context) {
	var req struct {
		Remember bool   `json:"remember"`
		Username string `json:"username" binding:"required"`
		Password string `json:"password" binding:"required"`
	}
	if err := c.ShouldBindJSON(&req); err != nil {
		c.JSON(http.StatusBadRequest, gin.H{"error": err.Error()})
		return
	}

	req.Username = strings.TrimSpace(req.Username)
	if req.Username == "" || strings.ContainsRune(req.Username, 0) || len(req.Password) > 72 {
		c.JSON(400, gin.H{"error": "Invalid username or password length."})
		return
	}
	user, err := h.DB.GetUserByUsername(c.Request.Context(), req.Username)
	if err != nil {
		log.Printf("login lookup: %v", err)
		c.JSON(http.StatusInternalServerError, gin.H{"error": "login failed"})
		return
	}
	if user == nil {
		c.JSON(http.StatusUnauthorized, gin.H{"error": "invalid credentials"})
		return
	}
	if bcrypt.CompareHashAndPassword([]byte(user.PasswordHash), []byte(req.Password)) != nil {
		c.JSON(http.StatusUnauthorized, gin.H{"error": "invalid credentials"})
		return
	}

	// Backfill player_id for users created before the column was added
	if user.PlayerID == "" {
		err = withPlayerID(func(id string) error {
			var updateErr error
			user.PlayerID, updateErr = h.DB.UpdatePlayerID(c.Request.Context(), user.ID, id)
			return updateErr
		})
		if err != nil {
			log.Printf("backfill player_id: %v", err)
			c.JSON(http.StatusInternalServerError, gin.H{"error": "login failed"})
			return
		}
	}
	h.startSession(c, user, http.StatusOK, req.Remember)
}

func sessionID(secret string) string {
	sum := sha256.Sum256([]byte(secret))
	return hex.EncodeToString(sum[:])
}

func (h *AuthHandler) startSession(c *gin.Context, u *model.User, status int, remember bool) {
	sid := uuid.NewString()
	ttl := time.Duration(h.Cfg.JWTExpiryHours) * time.Hour
	var refresh string
	if remember {
		buf := make([]byte, 32)
		if _, err := rand.Read(buf); err != nil {
			middleware.Unavailable(c)
			return
		}
		refresh = hex.EncodeToString(buf)
		sid = sessionID(refresh)
		ttl = 30 * 24 * time.Hour
	}
	if h.Rdb == nil || h.Rdb.Set(c.Request.Context(), "session:"+sid, u.ID, ttl).Err() != nil {
		middleware.Unavailable(c)
		return
	}
	h.issue(c, u, status, sid, refresh)
}

func (h *AuthHandler) issue(c *gin.Context, u *model.User, status int, sid, refresh string) {
	claims := jwt.MapClaims{"user_id": u.ID, "player_id": u.PlayerID, "username": u.Username,
		"sid": sid, "jti": uuid.NewString(), "exp": time.Now().Add(time.Duration(h.Cfg.JWTExpiryHours) * time.Hour).Unix()}
	token, err := jwt.NewWithClaims(jwt.SigningMethodHS256, claims).SignedString([]byte(h.Cfg.JWTSecret))
	if err != nil {
		middleware.Unavailable(c)
		return
	}
	res := gin.H{"token": token, "player_id": u.PlayerID, "user": u}
	if refresh != "" {
		res["refresh_token"] = refresh
	}
	c.Header("Cache-Control", "no-store")
	c.JSON(status, res)
}

func readSession(c *gin.Context) string {
	var req struct {
		Token string `json:"refresh_token" binding:"required,len=64,hexadecimal"`
	}
	if c.ShouldBindJSON(&req) != nil {
		c.JSON(401, gin.H{"error": "invalid session"})
		return ""
	}
	return sessionID(req.Token)
}

func (h *AuthHandler) Refresh(c *gin.Context) {
	sid := readSession(c)
	if sid == "" {
		return
	}
	ctx := c.Request.Context()
	id, err := h.Rdb.Get(ctx, "session:"+sid).Result()
	if err == redis.Nil {
		c.JSON(401, gin.H{"error": "session expired"})
		return
	}
	if err != nil {
		middleware.Unavailable(c)
		return
	}
	user, err := h.DB.GetUserByID(ctx, id)
	if err != nil {
		middleware.Unavailable(c)
		return
	}
	if user == nil {
		c.JSON(401, gin.H{"error": "session expired"})
		return
	}
	// Absolute expiry: refresh never extends or recreates the Redis session.
	h.issue(c, user, 200, sid, "")
}

// A remembered client can sign out even after its access JWT expired.
func (h *AuthHandler) Revoke(c *gin.Context) {
	sid := readSession(c)
	if sid == "" {
		return
	}
	c.Set("session_key", "session:"+sid)
	h.Logout(c)
}

func (h *AuthHandler) Logout(c *gin.Context) {
	if h.Rdb == nil {
		middleware.Unavailable(c)
		return
	}
	ctx := c.Request.Context()
	var err error
	if key := c.GetString("session_key"); key != "" {
		err = h.Rdb.Del(ctx, key).Err()
	} else if raw := c.GetString("token_str"); raw != "" && c.GetDuration("legacy_ttl") > 0 {
		err = h.Rdb.Set(ctx, "blacklist:"+raw, "1", c.GetDuration("legacy_ttl")+time.Second).Err()
	} else {
		c.JSON(401, gin.H{"error": "invalid session"})
		return
	}
	if err != nil {
		middleware.Unavailable(c)
		return
	}
	c.JSON(http.StatusOK, gin.H{"ok": true})
}
