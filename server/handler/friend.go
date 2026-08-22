package handler

import (
	"net/http"
	"strings"
	"voicechat-server/model"
	"voicechat-server/store"

	"github.com/gin-gonic/gin"
)

type FriendHandler struct {
	DB *store.DB
}

func (h *FriendHandler) List(c *gin.Context) {
	userID := c.GetString("user_id")
	friends, err := h.DB.ListFriends(c.Request.Context(), userID)
	if err != nil {
		c.JSON(http.StatusInternalServerError, gin.H{"error": "list friends failed"})
		return
	}
	if friends == nil {
		friends = []model.FriendInfo{}
	}
	c.JSON(http.StatusOK, friends)
}

func (h *FriendHandler) ListRequests(c *gin.Context) {
	userID := c.GetString("user_id")
	incoming, err := h.DB.ListIncomingRequests(c.Request.Context(), userID)
	if err != nil {
		c.JSON(http.StatusInternalServerError, gin.H{"error": "list requests failed"})
		return
	}
	outgoing, err := h.DB.ListOutgoingRequests(c.Request.Context(), userID)
	if err != nil {
		c.JSON(http.StatusInternalServerError, gin.H{"error": "list requests failed"})
		return
	}
	if incoming == nil {
		incoming = []model.FriendRequest{}
	}
	if outgoing == nil {
		outgoing = []model.FriendRequest{}
	}
	c.JSON(http.StatusOK, gin.H{"incoming": incoming, "outgoing": outgoing})
}

func (h *FriendHandler) SendRequest(c *gin.Context) {
	var req struct {
		Query string `json:"query" binding:"required,min=2,max=32"`
	}
	if err := c.ShouldBindJSON(&req); err != nil {
		c.JSON(http.StatusBadRequest, gin.H{"error": "provide a username or player ID"})
		return
	}

	userID := c.GetString("user_id")
	target, err := h.DB.GetUserByPlayerIDOrUsername(c.Request.Context(), strings.TrimSpace(req.Query))
	if err != nil {
		c.JSON(http.StatusInternalServerError, gin.H{"error": "lookup failed"})
		return
	}
	if target == nil {
		c.JSON(http.StatusNotFound, gin.H{"error": "user not found"})
		return
	}
	if target.ID == userID {
		c.JSON(http.StatusBadRequest, gin.H{"error": "cannot add yourself"})
		return
	}

	existing, err := h.DB.GetFriendshipBetween(c.Request.Context(), userID, target.ID)
	if err != nil {
		c.JSON(http.StatusInternalServerError, gin.H{"error": "lookup failed"})
		return
	}
	if existing != nil {
		switch existing.Status {
		case "accepted":
			c.JSON(http.StatusConflict, gin.H{"error": "already friends"})
		case "pending":
			if existing.RequesterID == userID {
				c.JSON(http.StatusConflict, gin.H{"error": "request already sent"})
			} else {
				// They already asked us — accept instead.
				if err := h.DB.AcceptFriendRequest(c.Request.Context(), existing.ID, userID); err != nil {
					c.JSON(http.StatusInternalServerError, gin.H{"error": "accept failed"})
					return
				}
				c.JSON(http.StatusOK, gin.H{"accepted": true})
			}
			return
		}
		return
	}

	if _, err := h.DB.CreateFriendRequest(c.Request.Context(), userID, target.ID); err != nil {
		c.JSON(http.StatusInternalServerError, gin.H{"error": "send request failed"})
		return
	}
	c.JSON(http.StatusCreated, gin.H{"sent": true, "user": gin.H{
		"user_id":   target.ID,
		"username":  target.Username,
		"player_id": target.PlayerID,
	}})
}

func (h *FriendHandler) AcceptRequest(c *gin.Context) {
	userID := c.GetString("user_id")
	if err := h.DB.AcceptFriendRequest(c.Request.Context(), c.Param("id"), userID); err != nil {
		c.JSON(http.StatusNotFound, gin.H{"error": "request not found"})
		return
	}
	c.JSON(http.StatusOK, gin.H{"accepted": true})
}

func (h *FriendHandler) DeleteRequest(c *gin.Context) {
	userID := c.GetString("user_id")
	if err := h.DB.DeleteFriendRequest(c.Request.Context(), c.Param("id"), userID); err != nil {
		c.JSON(http.StatusNotFound, gin.H{"error": "request not found"})
		return
	}
	c.JSON(http.StatusOK, gin.H{"deleted": true})
}

func (h *FriendHandler) Remove(c *gin.Context) {
	userID := c.GetString("user_id")
	if err := h.DB.RemoveFriend(c.Request.Context(), userID, c.Param("userId")); err != nil {
		c.JSON(http.StatusNotFound, gin.H{"error": "friend not found"})
		return
	}
	c.JSON(http.StatusOK, gin.H{"removed": true})
}
