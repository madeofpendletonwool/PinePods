use yew_router::Routable;

#[derive(Clone, Routable, PartialEq)]
pub enum Route {
    #[at("/")]
    Login,
    #[at("/home")]
    Home,
    #[at("/feed")]
    Feed,
    #[at("/inbox")]
    Inbox,
    #[at("/notes")]
    Notes,
    #[at("/ask")]
    Ask,
    #[not_found]
    #[at("/404")]
    NotFound,
    #[at("/change_server")]
    ChangeServer,
    #[at("/queue")]
    Queue,
    #[at("/saved")]
    Saved,
    #[at("/collections")]
    Collections,
    #[at("/settings")]
    Settings,
    #[at("/history")]
    PodHistory,
    #[at("/downloads")]
    Downloads,
    #[at("/local_downloads")]
    LocalDownloads,
    #[at("/search")]
    Search,
    #[at("/user_stats")]
    UserStats,
    #[at("/sign_out")]
    LogOut,
    #[at("/person/:key")]
    Person { key: String },
    #[at("/pod_layout")]
    PodLayout,
    #[at("/people_subs")]
    SubscribedPeople,
    #[at("/discover")]
    Discover,
    // Kept as an alias so pre-rename links/bookmarks still resolve to the Discover page.
    #[at("/discover_hosts")]
    DiscoverHosts,
    #[at("/search_new")]
    SearchNew,
    #[at("/podcasts")]
    Podcasts,
    #[at("/episode_layout")]
    EpisodeLayout,
    #[at("/episode")]
    Episode,
    #[at("/youtube_layout")]
    YoutubeLayout,
    #[at("/playlists")]
    Playlists,
    #[at("/shared_episode/:url_key")]
    SharedEpisode { url_key: String },
    #[at("/oauth/callback")]
    OAuthCallback,
    #[at("/playlist/:id")]
    PlaylistDetail { id: i32 },
}
