package handler

import (
	"fmt"
	"log"
	"net/http"
	"time"
	"voicechat-server/config"
	"voicechat-server/store"

	"github.com/gin-gonic/gin"
	"github.com/golang-jwt/jwt/v5"
)

type MediasoupHandler struct {
	Cfg *config.Config
	DB  *store.DB
}

// mintMediasoupToken issues a short-lived, room-scoped JWT. The mediasoup
// server verifies signature AND that the roomId claim matches the room being
// connected, so a valid login token alone can no longer open any room.
func mintMediasoupToken(cfg *config.Config, roomID, userID, playerID, username, sid string) (string, error) {
	now := time.Now()
	claims := jwt.MapClaims{
		"user_id":   userID,
		"player_id": playerID,
		"username":  username,
		"roomId":    roomID,
		"iat":       now.Unix(),
		"exp":       now.Add(5 * time.Minute).Unix(),
	}
	if sid != "" {
		claims["sid"] = sid
	}
	return jwt.NewWithClaims(jwt.SigningMethodHS256, claims).SignedString([]byte(cfg.JWTSecret))
}

func (h *MediasoupHandler) GetConnectionInfo(c *gin.Context) {
	roomID := c.Param("id")

	userID := c.GetString("user_id")
	member, err := h.DB.IsRoomMember(c.Request.Context(), roomID, userID)
	if err != nil {
		log.Printf("membership check room=%s user=%s: %v", roomID, userID, err)
		c.JSON(http.StatusInternalServerError, gin.H{"error": "membership check failed"})
		return
	}
	if !member {
		c.JSON(http.StatusForbidden, gin.H{"error": "not a room member"})
		return
	}

	scoped, err := mintMediasoupToken(h.Cfg, roomID, userID, c.GetString("player_id"), c.GetString("username"), c.GetString("sid"))
	if err != nil {
		log.Printf("mint mediasoup token: %v", err)
		c.JSON(http.StatusInternalServerError, gin.H{"error": "token issue failed"})
		return
	}

	wsHost := h.Cfg.MediasoupWSHost
	wsPort := h.Cfg.MediasoupWSPort
	proto := "ws"
	if h.Cfg.MediasoupWSSecure {
		proto = "wss"
	}
	var wsURL string
	if wsPort == "443" && h.Cfg.MediasoupWSSecure {
		wsURL = fmt.Sprintf("%s://%s", proto, wsHost)
	} else {
		wsURL = fmt.Sprintf("%s://%s:%s", proto, wsHost, wsPort)
	}

	room, err := h.DB.GetRoomByID(c.Request.Context(), roomID)
	inviteCode := ""
	if err == nil && room != nil {
		inviteCode = room.InviteCode
	}

	c.JSON(http.StatusOK, gin.H{
		"room":             roomID,
		"invite_code":      inviteCode,
		"mediasoup_ws_url": wsURL,
		"token":            scoped,
	})
}
