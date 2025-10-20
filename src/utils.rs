/// Extract repository name from a Git URL
/// 
/// Examples:
/// - https://github.com/user/repo.git -> repo
/// - git@github.com:user/repo.git -> repo
/// - https://github.com/user/repo -> repo
pub fn extract_repo_name(repo_url: &str) -> String {
    let url = repo_url.trim_end_matches(".git");
    
    // Handle different URL formats
    if let Some(last_segment) = url.split('/').last() {
        if !last_segment.is_empty() {
            return last_segment.to_string();
        }
    }
    
    // Handle SSH URLs with colon
    if let Some(after_colon) = url.split(':').nth(1) {
        if let Some(last_segment) = after_colon.split('/').last() {
            if !last_segment.is_empty() {
                return last_segment.to_string();
            }
        }
    }
    
    // Fallback to "unknown"
    "unknown".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_repo_name() {
        assert_eq!(
            extract_repo_name("https://github.com/user/myrepo.git"),
            "myrepo"
        );
        assert_eq!(
            extract_repo_name("git@github.com:user/myrepo.git"),
            "myrepo"
        );
        assert_eq!(
            extract_repo_name("https://github.com/user/myrepo"),
            "myrepo"
        );
    }
}
