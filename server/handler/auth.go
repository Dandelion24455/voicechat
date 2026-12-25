package handler

import (
	"crypto/rand"
	"errors"
	"log"
	"math/big"
	"net/http"
	"time"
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
		Username string `json:"username" binding:"required,min=2,max=32"`
		Password string `json:"password" binding:"required,min=6,max=128"`
	}
	if err := c.ShouldBindJSON(&req); err != nil {
		c.JSON(http.StatusBadRequest, gin.H{"error": "Username 2-32 chars. Password at least 6 chars, at most 72 bytes."})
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

	h.respondWithToken(c, user, http.StatusCreated)
}

func (h *AuthHandler) Login(c *gin.Context) {
	var req struct {
		Username string `json:"username" binding:"required"`
		Password string `json:"password" binding:"required"`
	}
	if err := c.ShouldBindJSON(&req); err != nil {
		c.JSON(http.StatusBadRequest, gin.H{"error": err.Error()})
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
	h.respondWithToken(c, user, http.StatusOK)
}

func (h *AuthHandler) respondWithToken(c *gin.Context, user *model.User, status int) {
	token, err := h.generateToken(user)
	if err != nil {
		log.Printf("sign auth token: %v", err)
		c.JSON(http.StatusInternalServerError, gin.H{"error": "token issue failed"})
		return
	}
	c.JSON(status, gin.H{"token": token, "player_id": user.PlayerID, "user": user})
}

func (h *AuthHandler) Logout(c *gin.Context) {
	tokenStr := c.GetString("token_str")
	if tokenStr != "" && h.Rdb != nil {
		middleware.BlacklistToken(c.Request.Context(), h.Rdb, tokenStr)
	}
	c.JSON(http.StatusOK, gin.H{"ok": true})
}

func (h *AuthHandler) generateToken(user *model.User) (string, error) {
	claims := jwt.MapClaims{
		"user_id":   user.ID,
		"player_id": user.PlayerID,
		"username":  user.Username,
		"exp":       time.Now().Add(time.Duration(h.Cfg.JWTExpiryHours) * time.Hour).Unix(),
	}
	token := jwt.NewWithClaims(jwt.SigningMethodHS256, claims)
	return token.SignedString([]byte(h.Cfg.JWTSecret))
}
