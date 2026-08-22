package handler

import (
	"context"
	"net/http"
	"time"

	"voicechat-server/store"

	"github.com/gin-gonic/gin"
	"github.com/redis/go-redis/v9"
)

type HealthHandler struct {
	DB  *store.DB
	Rdb *redis.Client
}

func (h *HealthHandler) Check(c *gin.Context) {
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()

	status := gin.H{"db": "up", "redis": "up"}

	if err := h.DB.Ping(ctx); err != nil {
		status["db"] = "down"
		c.JSON(http.StatusServiceUnavailable, gin.H{"status": status})
		return
	}
	if err := h.Rdb.Ping(ctx).Err(); err != nil {
		status["redis"] = "down"
		c.JSON(http.StatusServiceUnavailable, gin.H{"status": status})
		return
	}

	c.JSON(http.StatusOK, gin.H{"status": status})
}
