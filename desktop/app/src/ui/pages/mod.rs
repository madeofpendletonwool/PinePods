mod collections;
mod episode;
mod episode_filters;
mod episodes;
mod home;
mod playlists;
mod podcasts;
mod search;
mod settings;

pub use collections::CollectionsPage;
pub use episode::EpisodePage;
pub use episodes::{EpisodesPage, Source};
pub use home::HomePage;
pub use playlists::{PlaylistsPage, named_icon};
pub use podcasts::PodcastsPage;
pub use search::SearchPage;
pub use settings::SettingsPage;
