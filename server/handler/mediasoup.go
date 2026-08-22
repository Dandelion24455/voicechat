package handler

import (
	"fmt"
	"net/http"
	"voicechat-server/config"
	"voicechat-server/store"

	"github.com/gin-gonic/gin"
)

type MediasoupHandler struct {
	Cfg *config.Config
	DB  *store.DB
}

func (h *MediasoupHandler) GetConnectionInfo(c *gin.Context) {
	roomID := c.Param("id")

	// Extract the raw JWT token from Authorization header for the client to use
	// when connecting to the mediasoup WebSocket server
	token := c.Query("token")
	if token == "" {
		token = c.GetHeader("Authorization")
		if len(token) > 7 && token[:7] == "Bearer " {
			token = token[7:]
		}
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
		"token":            token,
	})
}
