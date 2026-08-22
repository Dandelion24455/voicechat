package model

import "time"

type Friendship struct {
	ID          string    `json:"id"`
	RequesterID string    `json:"requester_id"`
	AddresseeID string    `json:"addressee_id"`
	Status      string    `json:"status"`
	CreatedAt   time.Time `json:"created_at"`
}

type FriendInfo struct {
	UserID   string `json:"user_id"`
	Username string `json:"username"`
	PlayerID string `json:"player_id"`
}

type FriendRequest struct {
	ID        string     `json:"id"`
	User      FriendInfo `json:"user"`
	CreatedAt time.Time  `json:"created_at"`
}
